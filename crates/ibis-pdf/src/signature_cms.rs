// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Detached CMS signature-value inspection. Embedded certificates supply keys only.

use std::cell::OnceCell;

use cms::cert::CertificateChoices;
use cms::content_info::{CmsVersion, ContentInfo};
use cms::signed_data::{SignedAttributes, SignedData, SignerIdentifier, SignerInfo};
use sha2::{Digest, Sha256, Sha384, Sha512};
use x509_cert::Certificate;
use x509_cert::der::asn1::{Any, ObjectIdentifier, OctetString};

use crate::signature_evidence::{Evidence, ValidationPolicy};
use crate::signature_timestamp::{self, TimestampEvidence};
use x509_cert::der::{Decode, Encode, Reader, Sequence, SliceReader, Tag, Tagged};
use x509_cert::ext::pkix::SubjectKeyIdentifier;
use x509_cert::spki::{AlgorithmIdentifierOwned, SubjectPublicKeyInfoOwned};

const DATA: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.113549.1.7.1");
const SIGNED_DATA: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.113549.1.7.2");
const CONTENT_TYPE: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.113549.1.9.3");
const MESSAGE_DIGEST: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.113549.1.9.4");
const ALGORITHM_PROTECTION: ObjectIdentifier =
    ObjectIdentifier::new_unwrap("1.2.840.113549.1.9.52");
pub(crate) const SHA256: ObjectIdentifier = ObjectIdentifier::new_unwrap("2.16.840.1.101.3.4.2.1");
pub(crate) const SHA384: ObjectIdentifier = ObjectIdentifier::new_unwrap("2.16.840.1.101.3.4.2.2");
pub(crate) const SHA512: ObjectIdentifier = ObjectIdentifier::new_unwrap("2.16.840.1.101.3.4.2.3");
const RSA: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.113549.1.1.1");
const RSA_SHA256: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.113549.1.1.11");
const RSA_SHA384: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.113549.1.1.12");
const RSA_SHA512: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.113549.1.1.13");
const EC: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.10045.2.1");
const ECDSA_SHA256: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.10045.4.3.2");
const ECDSA_SHA384: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.10045.4.3.3");
const P256: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.10045.3.1.7");
const P384: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.3.132.0.34");
const ML_DSA_44: ObjectIdentifier = ObjectIdentifier::new_unwrap("2.16.840.1.101.3.4.3.17");
const ML_DSA_65: ObjectIdentifier = ObjectIdentifier::new_unwrap("2.16.840.1.101.3.4.3.18");
const ML_DSA_87: ObjectIdentifier = ObjectIdentifier::new_unwrap("2.16.840.1.101.3.4.3.19");
const SLH_DSA_SHA2_128S: ObjectIdentifier = ObjectIdentifier::new_unwrap("2.16.840.1.101.3.4.3.20");
const SLH_DSA_SHA2_128F: ObjectIdentifier = ObjectIdentifier::new_unwrap("2.16.840.1.101.3.4.3.21");
const SLH_DSA_SHA2_192S: ObjectIdentifier = ObjectIdentifier::new_unwrap("2.16.840.1.101.3.4.3.22");
const SLH_DSA_SHA2_192F: ObjectIdentifier = ObjectIdentifier::new_unwrap("2.16.840.1.101.3.4.3.23");
const SLH_DSA_SHA2_256S: ObjectIdentifier = ObjectIdentifier::new_unwrap("2.16.840.1.101.3.4.3.24");
const SLH_DSA_SHA2_256F: ObjectIdentifier = ObjectIdentifier::new_unwrap("2.16.840.1.101.3.4.3.25");
const SLH_DSA_SHAKE_128S: ObjectIdentifier = ObjectIdentifier::new_unwrap("2.16.840.1.101.3.4.3.26");
const SLH_DSA_SHAKE_128F: ObjectIdentifier = ObjectIdentifier::new_unwrap("2.16.840.1.101.3.4.3.27");
const SLH_DSA_SHAKE_192S: ObjectIdentifier = ObjectIdentifier::new_unwrap("2.16.840.1.101.3.4.3.28");
const SLH_DSA_SHAKE_192F: ObjectIdentifier = ObjectIdentifier::new_unwrap("2.16.840.1.101.3.4.3.29");
const SLH_DSA_SHAKE_256S: ObjectIdentifier = ObjectIdentifier::new_unwrap("2.16.840.1.101.3.4.3.30");
const SLH_DSA_SHAKE_256F: ObjectIdentifier = ObjectIdentifier::new_unwrap("2.16.840.1.101.3.4.3.31");
const FN_DSA_512: ObjectIdentifier = ObjectIdentifier::new_unwrap("2.16.840.1.101.3.4.3.32");
const FN_DSA_1024: ObjectIdentifier = ObjectIdentifier::new_unwrap("2.16.840.1.101.3.4.3.33");
const FN_DSA_512_OQS: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.3.9999.3.1");
const FN_DSA_1024_OQS: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.3.9999.3.4");

/// Create detached CMS for a SHA-256 PDF digest using a provider that accepts
/// a SHA-256 digest of the DER signed attributes and returns an RSA signature.
pub fn create_rsa_sha256(
    document_digest: [u8; 32],
    certificate_der: &[u8],
    issuer_der: Option<&[u8]>,
    sign: impl FnOnce([u8; 32]) -> crate::Result<Vec<u8>>,
) -> crate::Result<Vec<u8>> {
    use cms::cert::IssuerAndSerialNumber;
    use cms::signed_data::{CertificateSet, EncapsulatedContentInfo};
    use x509_cert::attr::Attribute;
    use x509_cert::der::asn1::{Null, SetOfVec};
    use x509_cert::Certificate;

    let malformed = |error: der::Error| crate::Error::new(format!("Invalid CMS or certificate DER: {error}"));
    let certificate = Certificate::from_der(certificate_der).map_err(malformed)?;
    let issuer = issuer_der.map(Certificate::from_der).transpose().map_err(malformed)?;
    let digest_algorithm = AlgorithmIdentifierOwned { oid: SHA256, parameters: Some(Any::from(Null)) };
    let signature_algorithm = AlgorithmIdentifierOwned { oid: RSA, parameters: Some(Any::from(Null)) };
    let content_type = Attribute {
        oid: CONTENT_TYPE,
        values: SetOfVec::try_from(vec![Any::encode_from(&DATA).map_err(malformed)?]).map_err(malformed)?,
    };
    let digest_value = OctetString::new(document_digest.to_vec()).map_err(malformed)?;
    let message_digest = Attribute {
        oid: MESSAGE_DIGEST,
        values: SetOfVec::try_from(vec![Any::encode_from(&digest_value).map_err(malformed)?]).map_err(malformed)?,
    };
    let signed_attrs = SetOfVec::try_from(vec![content_type, message_digest]).map_err(malformed)?;
    let signed_digest = Sha256::digest(signed_attrs.to_der().map_err(malformed)?);
    let signature = OctetString::new(sign(signed_digest.into())?).map_err(malformed)?;
    let signer = SignerInfo {
        version: CmsVersion::V1,
        sid: SignerIdentifier::IssuerAndSerialNumber(IssuerAndSerialNumber {
            issuer: certificate.tbs_certificate.issuer.clone(),
            serial_number: certificate.tbs_certificate.serial_number.clone(),
        }),
        digest_alg: digest_algorithm.clone(),
        signed_attrs: Some(signed_attrs),
        signature_algorithm,
        signature,
        unsigned_attrs: None,
    };
    let certificates: Vec<_> = std::iter::once(certificate)
        .chain(issuer)
        .map(CertificateChoices::Certificate)
        .collect();
    let data = SignedData {
        version: CmsVersion::V1,
        digest_algorithms: SetOfVec::try_from(vec![digest_algorithm]).map_err(malformed)?,
        encap_content_info: EncapsulatedContentInfo { econtent_type: DATA, econtent: None },
        certificates: Some(CertificateSet::try_from(certificates).map_err(malformed)?),
        crls: None,
        signer_infos: vec![signer].try_into().map_err(malformed)?,
    };
    ContentInfo {
        content_type: SIGNED_DATA,
        content: Any::encode_from(&data).map_err(malformed)?,
    }.to_der().map_err(malformed)
}

/// Create detached CMS `SignedData` for pure PQC algorithms (e.g. ML-DSA, SLH-DSA)
/// where `parameters` are absent on `digest_alg` and `signature_algorithm`, and the
/// signing callback receives the DER-encoded `SignedAttributes` directly (RFC 9882 / RFC 9814).
pub fn create_pqc_detached_cms(
    signature_oid: ObjectIdentifier,
    digest_oid: ObjectIdentifier,
    document_digest: &[u8],
    certificate_der: &[u8],
    issuer_der: Option<&[u8]>,
    sign: impl FnOnce(&[u8]) -> crate::Result<Vec<u8>>,
) -> crate::Result<Vec<u8>> {
    use cms::cert::IssuerAndSerialNumber;
    use cms::signed_data::{CertificateSet, EncapsulatedContentInfo};
    use x509_cert::attr::Attribute;
    use x509_cert::der::asn1::SetOfVec;
    use x509_cert::Certificate;

    let malformed =
        |error: der::Error| crate::Error::new(format!("Invalid CMS or certificate DER: {error}"));
    let certificate = Certificate::from_der(certificate_der).map_err(malformed)?;
    let issuer = issuer_der
        .map(Certificate::from_der)
        .transpose()
        .map_err(malformed)?;
    let digest_algorithm = AlgorithmIdentifierOwned {
        oid: digest_oid,
        parameters: None,
    };
    let signature_algorithm = AlgorithmIdentifierOwned {
        oid: signature_oid,
        parameters: None,
    };
    let content_type = Attribute {
        oid: CONTENT_TYPE,
        values: SetOfVec::try_from(vec![Any::encode_from(&DATA).map_err(malformed)?])
            .map_err(malformed)?,
    };
    let digest_value = OctetString::new(document_digest.to_vec()).map_err(malformed)?;
    let message_digest = Attribute {
        oid: MESSAGE_DIGEST,
        values: SetOfVec::try_from(vec![Any::encode_from(&digest_value).map_err(malformed)?])
            .map_err(malformed)?,
    };
    let signed_attrs =
        SetOfVec::try_from(vec![content_type, message_digest]).map_err(malformed)?;
    let attrs_der = signed_attrs.to_der().map_err(malformed)?;
    let signature = OctetString::new(sign(&attrs_der)?).map_err(malformed)?;
    let signer = SignerInfo {
        version: CmsVersion::V1,
        sid: SignerIdentifier::IssuerAndSerialNumber(IssuerAndSerialNumber {
            issuer: certificate.tbs_certificate.issuer.clone(),
            serial_number: certificate.tbs_certificate.serial_number.clone(),
        }),
        digest_alg: digest_algorithm.clone(),
        signed_attrs: Some(signed_attrs),
        signature_algorithm,
        signature,
        unsigned_attrs: None,
    };
    let certificates: Vec<_> = std::iter::once(certificate)
        .chain(issuer)
        .map(CertificateChoices::Certificate)
        .collect();
    let data = SignedData {
        version: CmsVersion::V1,
        digest_algorithms: SetOfVec::try_from(vec![digest_algorithm]).map_err(malformed)?,
        encap_content_info: EncapsulatedContentInfo {
            econtent_type: DATA,
            econtent: None,
        },
        certificates: Some(CertificateSet::try_from(certificates).map_err(malformed)?),
        crls: None,
        signer_infos: vec![signer].try_into().map_err(malformed)?,
    };
    ContentInfo {
        content_type: SIGNED_DATA,
        content: Any::encode_from(&data).map_err(malformed)?,
    }
    .to_der()
    .map_err(malformed)
}

/// Convenience helper for RFC 9882 / CNSA 2.0 pure `ML-DSA-87` detached CMS with SHA-512.
pub fn create_mldsa87_cms(
    document_sha512: [u8; 64],
    certificate_der: &[u8],
    issuer_der: Option<&[u8]>,
    sign_attrs_der: impl FnOnce(&[u8]) -> crate::Result<Vec<u8>>,
) -> crate::Result<Vec<u8>> {
    create_pqc_detached_cms(
        ML_DSA_87,
        SHA512,
        &document_sha512,
        certificate_der,
        issuer_der,
        sign_attrs_der,
    )
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CmsInspection {
    Unsupported,
    InvalidByteRange,
    Malformed,
    Signers(Vec<CmsSigner>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CmsSigner {
    pub signature_oid: String,
    pub digest_oid: String,
    pub signature_name: Option<&'static str>,
    pub digest_name: Option<&'static str>,
    pub status: CmsSignerStatus,
    pub evidence: Evidence,
    pub timestamp: Option<TimestampEvidence>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CmsSignerStatus {
    MatchesEmbeddedKey,
    ContentDigestMismatch,
    SignatureMismatch,
    MissingOrAmbiguousCertificate,
    Unsupported,
    Malformed,
}

pub(crate) fn decode_signed_data(
    cms: &[u8],
    allow_padding: bool,
) -> Result<SignedData, CmsInspection> {
    // PDF producers reserve space in the Contents string and pad the DER with zeros.
    // Keep the DER length authoritative, including any zero bytes inside the value.
    const MAX_CONTENTS_LEN: usize = 1024 * 1024;
    let Ok(mut reader) = SliceReader::new(cms) else {
        return Err(CmsInspection::Malformed);
    };
    if cms.len() > MAX_CONTENTS_LEN {
        return Err(CmsInspection::Unsupported);
    }
    let Ok(info) = ContentInfo::decode(&mut reader) else {
        return Err(CmsInspection::Malformed);
    };
    let Ok(padding) = reader.read_slice(reader.remaining_len()) else {
        return Err(CmsInspection::Malformed);
    };
    if (!allow_padding && !padding.is_empty()) || padding.iter().any(|&byte| byte != 0) {
        return Err(CmsInspection::Malformed);
    }
    if info.content_type != SIGNED_DATA {
        return Err(CmsInspection::Unsupported);
    }
    let Ok(data) = info.content.decode_as::<SignedData>() else {
        return Err(CmsInspection::Malformed);
    };
    // The decoder may normalize SET OF order. Do not silently verify a
    // different DER encoding of signed attributes.
    if data
        .to_der()
        .ok()
        .zip(info.content.to_der().ok())
        .is_none_or(|(decoded, original)| decoded != original)
    {
        return Err(CmsInspection::Malformed);
    }
    Ok(data)
}

pub(crate) fn inspect(
    cms: &[u8],
    content: [&[u8]; 2],
    policy: &ValidationPolicy<'_>,
    document_time: Option<u64>,
    require_certificate_binding: bool,
) -> CmsInspection {
    let data = match decode_signed_data(cms, true) {
        Ok(data) => data,
        Err(status) => return status,
    };
    if data.encap_content_info.econtent_type != DATA || data.encap_content_info.econtent.is_some() {
        return CmsInspection::Unsupported;
    }
    if data.signer_infos.0.is_empty() {
        return CmsInspection::Malformed;
    }
    if data.signer_infos.0.len() > 16 {
        return CmsInspection::Unsupported;
    }
    let digests = ContentDigests::new(content);
    CmsInspection::Signers(
        data.signer_infos
            .0
            .iter()
            .map(|signer| {
                let verified = inspect_signer(&data, signer, &digests, DATA);
                let (evidence, timestamp) = match verified {
                    Ok(cert) => {
                        let timestamp = signature_timestamp::signature_timestamp(signer, policy);
                        let time = timestamp
                            .as_ref()
                            .and_then(TimestampEvidence::trusted_time)
                            .into_iter()
                            .chain(document_time)
                            .min();
                        let evidence = match signature_timestamp::certificate_binding(signer, cert)
                        {
                            Ok(Some(true)) => policy.evaluate(&data, cert, time, false),
                            Ok(None) if !require_certificate_binding => {
                                policy.evaluate(&data, cert, time, false)
                            }
                            _ => Evidence {
                                trust: crate::signature_evidence::CertificateTrust::Invalid,
                                ..Evidence::default()
                            },
                        };
                        (evidence, timestamp)
                    }
                    Err(_) => (Evidence::default(), None),
                };
                CmsSigner {
                    signature_oid: signer.signature_algorithm.oid.to_string(),
                    digest_oid: signer.digest_alg.oid.to_string(),
                    signature_name: match signer.signature_algorithm.oid {
                        RSA | RSA_SHA256 | RSA_SHA384 | RSA_SHA512 => Some("RSA PKCS #1 v1.5"),
                        ECDSA_SHA256 | ECDSA_SHA384 => Some("ECDSA"),
                        ML_DSA_44 => Some("ML-DSA-44"),
                        ML_DSA_65 => Some("ML-DSA-65"),
                        ML_DSA_87 => Some("ML-DSA-87"),
                        SLH_DSA_SHA2_128S => Some("SLH-DSA-SHA2-128s"),
                        SLH_DSA_SHA2_128F => Some("SLH-DSA-SHA2-128f"),
                        SLH_DSA_SHA2_192S => Some("SLH-DSA-SHA2-192s"),
                        SLH_DSA_SHA2_192F => Some("SLH-DSA-SHA2-192f"),
                        SLH_DSA_SHA2_256S => Some("SLH-DSA-SHA2-256s"),
                        SLH_DSA_SHA2_256F => Some("SLH-DSA-SHA2-256f"),
                        SLH_DSA_SHAKE_128S => Some("SLH-DSA-SHAKE-128s"),
                        SLH_DSA_SHAKE_128F => Some("SLH-DSA-SHAKE-128f"),
                        SLH_DSA_SHAKE_192S => Some("SLH-DSA-SHAKE-192s"),
                        SLH_DSA_SHAKE_192F => Some("SLH-DSA-SHAKE-192f"),
                        SLH_DSA_SHAKE_256S => Some("SLH-DSA-SHAKE-256s"),
                        SLH_DSA_SHAKE_256F => Some("SLH-DSA-SHAKE-256f"),
                        FN_DSA_512 | FN_DSA_512_OQS => Some("FN-DSA-512"),
                        FN_DSA_1024 | FN_DSA_1024_OQS => Some("FN-DSA-1024"),
                        _ => None,
                    },
                    digest_name: match signer.digest_alg.oid {
                        SHA256 => Some("SHA-256"),
                        SHA384 => Some("SHA-384"),
                        SHA512 => Some("SHA-512"),
                        _ => None,
                    },
                    status: verified
                        .err()
                        .unwrap_or(CmsSignerStatus::MatchesEmbeddedKey),
                    evidence,
                    timestamp,
                }
            })
            .collect(),
    )
}

pub(crate) struct ContentDigests<'a> {
    content: [&'a [u8]; 2],
    sha256: OnceCell<[u8; 32]>,
    sha384: OnceCell<[u8; 48]>,
    sha512: OnceCell<[u8; 64]>,
}

impl<'a> ContentDigests<'a> {
    pub(crate) fn new(content: [&'a [u8]; 2]) -> Self {
        Self {
            content,
            sha256: OnceCell::new(),
            sha384: OnceCell::new(),
            sha512: OnceCell::new(),
        }
    }

    pub(crate) fn get(&self, oid: ObjectIdentifier) -> Option<&[u8]> {
        Some(match oid {
            SHA256 => self
                .sha256
                .get_or_init(|| digest::<Sha256>(self.content).into()),
            SHA384 => self
                .sha384
                .get_or_init(|| digest::<Sha384>(self.content).into()),
            SHA512 => self
                .sha512
                .get_or_init(|| digest::<Sha512>(self.content).into()),
            _ => return None,
        })
    }
}

fn digest<D: Digest>(content: [&[u8]; 2]) -> sha2::digest::Output<D> {
    let mut hash = D::new();
    hash.update(content[0]);
    hash.update(content[1]);
    hash.finalize()
}

#[derive(Sequence)]
struct AlgorithmProtection {
    digest_algorithm: AlgorithmIdentifierOwned,
    #[asn1(context_specific = "1", tag_mode = "IMPLICIT")]
    signature_algorithm: AlgorithmIdentifierOwned,
}

pub(crate) fn attribute(
    attrs: &SignedAttributes,
    oid: ObjectIdentifier,
) -> Result<Option<&Any>, CmsSignerStatus> {
    let mut found = attrs.iter().filter(|attr| attr.oid == oid);
    match found.next() {
        Some(attr) if found.next().is_none() && attr.values.len() == 1 => Ok(attr.values.get(0)),
        Some(_) => Err(CmsSignerStatus::Malformed),
        None => Ok(None),
    }
}

pub(crate) fn null_or_absent(algorithm: &AlgorithmIdentifierOwned) -> bool {
    algorithm
        .parameters
        .as_ref()
        .is_none_or(|param| param.tag() == Tag::Null && param.value().is_empty())
}

fn same_digest(left: &AlgorithmIdentifierOwned, right: &AlgorithmIdentifierOwned) -> bool {
    left.oid == right.oid && null_or_absent(left) && null_or_absent(right)
}

pub(crate) fn inspect_signer<'a>(
    data: &'a SignedData,
    signer: &SignerInfo,
    digests: &ContentDigests<'_>,
    content_type: ObjectIdentifier,
) -> Result<&'a Certificate, CmsSignerStatus> {
    use CmsSignerStatus::*;
    let version = match signer.sid {
        SignerIdentifier::IssuerAndSerialNumber(_) => CmsVersion::V1,
        SignerIdentifier::SubjectKeyIdentifier(_) => CmsVersion::V3,
    };
    if signer.version != version
        || !null_or_absent(&signer.digest_alg)
        || !data
            .digest_algorithms
            .iter()
            .any(|alg| same_digest(alg, &signer.digest_alg))
        || signer
            .unsigned_attrs
            .as_ref()
            .is_some_and(|attrs| attrs.iter().any(|attr| attr.oid == ALGORITHM_PROTECTION))
    {
        return Err(Malformed);
    }
    let content_digest = digests.get(signer.digest_alg.oid).ok_or(Unsupported)?;
    let attrs = signer.signed_attrs.as_ref().ok_or(Unsupported)?;
    if attribute(attrs, CONTENT_TYPE)?.and_then(|value| value.decode_as::<ObjectIdentifier>().ok())
        != Some(content_type)
    {
        return Err(Malformed);
    }
    let claimed: OctetString = attribute(attrs, MESSAGE_DIGEST)?
        .ok_or(Malformed)?
        .decode_as()
        .map_err(|_| Malformed)?;
    if let Some(protection) = attribute(attrs, ALGORITHM_PROTECTION)? {
        let protection: AlgorithmProtection = protection.decode_as().map_err(|_| Malformed)?;
        if !same_digest(&protection.digest_algorithm, &signer.digest_alg)
            || protection.signature_algorithm != signer.signature_algorithm
        {
            return Err(Malformed);
        }
    }
    if claimed.as_bytes() != content_digest {
        return Err(ContentDigestMismatch);
    }
    let mut candidates = data
        .certificates
        .iter()
        .flat_map(|certs| certs.0.iter())
        .filter_map(|choice| {
            let CertificateChoices::Certificate(cert) = choice else {
                return None;
            };
            let tbs = &cert.tbs_certificate;
            let matches = match &signer.sid {
                SignerIdentifier::IssuerAndSerialNumber(id) => {
                    tbs.issuer == id.issuer && tbs.serial_number == id.serial_number
                }
                SignerIdentifier::SubjectKeyIdentifier(id) => tbs
                    .get::<SubjectKeyIdentifier>()
                    .is_ok_and(|extension| extension.is_some_and(|(_, ski)| &ski == id)),
            };
            matches.then_some(cert)
        });
    let cert = candidates.next().ok_or(MissingOrAmbiguousCertificate)?;
    if candidates.next().is_some() {
        return Err(MissingOrAmbiguousCertificate);
    }
    let attrs_der = attrs.to_der().map_err(|_| Malformed)?;
    let status = verify(
        &signer.signature_algorithm,
        signer.digest_alg.oid,
        &cert.tbs_certificate.subject_public_key_info,
        &attrs_der,
        signer.signature.as_bytes(),
    )?;
    if is_pure_pqc_oid(signer.signature_algorithm.oid) && signer.digest_alg.parameters.is_some() {
        return Err(Malformed);
    }
    if status != MatchesEmbeddedKey {
        return Err(status);
    }
    Ok(cert)
}

fn is_pure_pqc_oid(oid: ObjectIdentifier) -> bool {
    matches!(
        oid,
        ML_DSA_44
            | ML_DSA_65
            | ML_DSA_87
            | SLH_DSA_SHA2_128S
            | SLH_DSA_SHA2_128F
            | SLH_DSA_SHA2_192S
            | SLH_DSA_SHA2_192F
            | SLH_DSA_SHA2_256S
            | SLH_DSA_SHA2_256F
            | SLH_DSA_SHAKE_128S
            | SLH_DSA_SHAKE_128F
            | SLH_DSA_SHAKE_192S
            | SLH_DSA_SHAKE_192F
            | SLH_DSA_SHAKE_256S
            | SLH_DSA_SHAKE_256F
    )
}

fn verify_mldsa_cms<P: ml_dsa::MlDsaParams>(
    alg: &AlgorithmIdentifierOwned,
    digest: ObjectIdentifier,
    key: &SubjectPublicKeyInfoOwned,
    key_bytes: &[u8],
    message: &[u8],
    signature: &[u8],
    expected_oid: ObjectIdentifier,
) -> Result<bool, CmsSignerStatus> {
    use CmsSignerStatus::*;
    if alg.parameters.is_some()
        || key.algorithm.oid != expected_oid
        || key.algorithm.parameters.is_some()
    {
        return Err(Malformed);
    }
    if digest != SHA512 {
        return Err(Unsupported);
    }
    let encoded = key_bytes.try_into().map_err(|_| Malformed)?;
    let vk = ml_dsa::VerifyingKey::<P>::decode(&encoded);
    let sig = ml_dsa::Signature::<P>::try_from(signature).map_err(|_| Malformed)?;
    Ok(vk.verify_with_context(message, b"", &sig))
}

fn verify_slhdsa_cms<P: slh_dsa::ParameterSet>(
    alg: &AlgorithmIdentifierOwned,
    digest: ObjectIdentifier,
    key: &SubjectPublicKeyInfoOwned,
    key_bytes: &[u8],
    message: &[u8],
    signature: &[u8],
    expected_oid: ObjectIdentifier,
) -> Result<bool, CmsSignerStatus> {
    use CmsSignerStatus::*;
    if alg.parameters.is_some()
        || key.algorithm.oid != expected_oid
        || key.algorithm.parameters.is_some()
    {
        return Err(Malformed);
    }
    if !matches!(digest, SHA256 | SHA384 | SHA512) {
        return Err(Unsupported);
    }
    let vk = slh_dsa::VerifyingKey::<P>::try_from(key_bytes).map_err(|_| Malformed)?;
    let sig = slh_dsa::Signature::<P>::try_from(signature).map_err(|_| Malformed)?;
    Ok(vk.try_verify_with_context(message, b"", &sig).is_ok())
}

fn verify_fndsa_cms(
    alg: &AlgorithmIdentifierOwned,
    digest: ObjectIdentifier,
    key: &SubjectPublicKeyInfoOwned,
    key_bytes: &[u8],
    message: &[u8],
    signature: &[u8],
    expected_oid: ObjectIdentifier,
    logn: u32,
) -> Result<bool, CmsSignerStatus> {
    use CmsSignerStatus::*;
    use fn_dsa::{DOMAIN_NONE, HASH_ID_RAW, VerifyingKey, VerifyingKeyStandard, signature_size, vrfy_key_size};
    if alg.parameters.is_some()
        || key.algorithm.oid != expected_oid
        || key.algorithm.parameters.is_some()
    {
        return Err(Malformed);
    }
    if !matches!(digest, SHA256 | SHA384 | SHA512) {
        return Err(Unsupported);
    }
    if key_bytes.len() != vrfy_key_size(logn)
        || signature.is_empty()
        || signature.len() > signature_size(logn)
    {
        return Err(Malformed);
    }
    let vk = VerifyingKeyStandard::decode(key_bytes).ok_or(Malformed)?;
    Ok(vk.verify(signature, &DOMAIN_NONE, &HASH_ID_RAW, message))
}

pub(crate) fn signature_digest(algorithm: ObjectIdentifier) -> Option<ObjectIdentifier> {
    Some(match algorithm {
        RSA_SHA256 | ECDSA_SHA256 | SLH_DSA_SHA2_128S | SLH_DSA_SHA2_128F
        | SLH_DSA_SHAKE_128S | SLH_DSA_SHAKE_128F | FN_DSA_512 | FN_DSA_512_OQS => SHA256,
        RSA_SHA384 | ECDSA_SHA384 => SHA384,
        RSA_SHA512
        | ML_DSA_44
        | ML_DSA_65
        | ML_DSA_87
        | SLH_DSA_SHA2_192S
        | SLH_DSA_SHA2_192F
        | SLH_DSA_SHA2_256S
        | SLH_DSA_SHA2_256F
        | SLH_DSA_SHAKE_192S
        | SLH_DSA_SHAKE_192F
        | SLH_DSA_SHAKE_256S
        | SLH_DSA_SHAKE_256F
        | FN_DSA_1024
        | FN_DSA_1024_OQS => SHA512,
        _ => return None,
    })
}

pub(crate) fn verify(
    alg: &AlgorithmIdentifierOwned,
    digest: ObjectIdentifier,
    key: &SubjectPublicKeyInfoOwned,
    message: &[u8],
    signature: &[u8],
) -> Result<CmsSignerStatus, CmsSignerStatus> {
    use CmsSignerStatus::*;
    use p256::ecdsa::signature::Verifier;
    let key_bytes = key.subject_public_key.as_bytes().ok_or(Malformed)?;
    let verified = match alg.oid {
        RSA | RSA_SHA256 | RSA_SHA384 | RSA_SHA512 => {
            if key.algorithm.oid != RSA
                || !null_or_absent(&key.algorithm)
                || !null_or_absent(alg)
                || !matches!(
                    (alg.oid, digest),
                    (RSA, _) | (RSA_SHA256, SHA256) | (RSA_SHA384, SHA384) | (RSA_SHA512, SHA512)
                )
            {
                return Err(Malformed);
            }
            use rsa::pkcs1::DecodeRsaPublicKey;
            let key = rsa::RsaPublicKey::from_pkcs1_der(key_bytes).map_err(|_| Malformed)?;
            match digest {
                SHA256 => key.verify(
                    rsa::Pkcs1v15Sign::new::<Sha256>(),
                    &Sha256::digest(message),
                    signature,
                ),
                SHA384 => key.verify(
                    rsa::Pkcs1v15Sign::new::<Sha384>(),
                    &Sha384::digest(message),
                    signature,
                ),
                SHA512 => key.verify(
                    rsa::Pkcs1v15Sign::new::<Sha512>(),
                    &Sha512::digest(message),
                    signature,
                ),
                _ => return Err(Unsupported),
            }
            .is_ok()
        }
        ECDSA_SHA256 | ECDSA_SHA384 => {
            if key.algorithm.oid != EC || alg.parameters.is_some() {
                return Err(Malformed);
            }
            let curve = key
                .algorithm
                .parameters
                .as_ref()
                .and_then(|any| any.decode_as::<ObjectIdentifier>().ok());
            match (alg.oid, digest, curve) {
                (ECDSA_SHA256, SHA256, Some(P256)) => {
                    let key = p256::ecdsa::VerifyingKey::from_sec1_bytes(key_bytes)
                        .map_err(|_| Malformed)?;
                    let sig = p256::ecdsa::Signature::from_der(signature).map_err(|_| Malformed)?;
                    key.verify(message, &sig).is_ok()
                }
                (ECDSA_SHA384, SHA384, Some(P384)) => {
                    let key = p384::ecdsa::VerifyingKey::from_sec1_bytes(key_bytes)
                        .map_err(|_| Malformed)?;
                    let sig = p384::ecdsa::Signature::from_der(signature).map_err(|_| Malformed)?;
                    key.verify(message, &sig).is_ok()
                }
                _ => return Err(Unsupported),
            }
        }
        ML_DSA_44 => verify_mldsa_cms::<ml_dsa::MlDsa44>(
            alg, digest, key, key_bytes, message, signature, ML_DSA_44,
        )?,
        ML_DSA_65 => verify_mldsa_cms::<ml_dsa::MlDsa65>(
            alg, digest, key, key_bytes, message, signature, ML_DSA_65,
        )?,
        ML_DSA_87 => verify_mldsa_cms::<ml_dsa::MlDsa87>(
            alg, digest, key, key_bytes, message, signature, ML_DSA_87,
        )?,
        SLH_DSA_SHA2_128S => verify_slhdsa_cms::<slh_dsa::Sha2_128s>(
            alg, digest, key, key_bytes, message, signature, SLH_DSA_SHA2_128S,
        )?,
        SLH_DSA_SHA2_128F => verify_slhdsa_cms::<slh_dsa::Sha2_128f>(
            alg, digest, key, key_bytes, message, signature, SLH_DSA_SHA2_128F,
        )?,
        SLH_DSA_SHA2_192S => verify_slhdsa_cms::<slh_dsa::Sha2_192s>(
            alg, digest, key, key_bytes, message, signature, SLH_DSA_SHA2_192S,
        )?,
        SLH_DSA_SHA2_192F => verify_slhdsa_cms::<slh_dsa::Sha2_192f>(
            alg, digest, key, key_bytes, message, signature, SLH_DSA_SHA2_192F,
        )?,
        SLH_DSA_SHA2_256S => verify_slhdsa_cms::<slh_dsa::Sha2_256s>(
            alg, digest, key, key_bytes, message, signature, SLH_DSA_SHA2_256S,
        )?,
        SLH_DSA_SHA2_256F => verify_slhdsa_cms::<slh_dsa::Sha2_256f>(
            alg, digest, key, key_bytes, message, signature, SLH_DSA_SHA2_256F,
        )?,
        SLH_DSA_SHAKE_128S => verify_slhdsa_cms::<slh_dsa::Shake128s>(
            alg, digest, key, key_bytes, message, signature, SLH_DSA_SHAKE_128S,
        )?,
        SLH_DSA_SHAKE_128F => verify_slhdsa_cms::<slh_dsa::Shake128f>(
            alg, digest, key, key_bytes, message, signature, SLH_DSA_SHAKE_128F,
        )?,
        SLH_DSA_SHAKE_192S => verify_slhdsa_cms::<slh_dsa::Shake192s>(
            alg, digest, key, key_bytes, message, signature, SLH_DSA_SHAKE_192S,
        )?,
        SLH_DSA_SHAKE_192F => verify_slhdsa_cms::<slh_dsa::Shake192f>(
            alg, digest, key, key_bytes, message, signature, SLH_DSA_SHAKE_192F,
        )?,
        SLH_DSA_SHAKE_256S => verify_slhdsa_cms::<slh_dsa::Shake256s>(
            alg, digest, key, key_bytes, message, signature, SLH_DSA_SHAKE_256S,
        )?,
        SLH_DSA_SHAKE_256F => verify_slhdsa_cms::<slh_dsa::Shake256f>(
            alg, digest, key, key_bytes, message, signature, SLH_DSA_SHAKE_256F,
        )?,
        FN_DSA_512 => verify_fndsa_cms(
            alg, digest, key, key_bytes, message, signature, FN_DSA_512, fn_dsa::FN_DSA_LOGN_512,
        )?,
        FN_DSA_512_OQS => verify_fndsa_cms(
            alg, digest, key, key_bytes, message, signature, FN_DSA_512_OQS, fn_dsa::FN_DSA_LOGN_512,
        )?,
        FN_DSA_1024 => verify_fndsa_cms(
            alg, digest, key, key_bytes, message, signature, FN_DSA_1024, fn_dsa::FN_DSA_LOGN_1024,
        )?,
        FN_DSA_1024_OQS => verify_fndsa_cms(
            alg, digest, key, key_bytes, message, signature, FN_DSA_1024_OQS, fn_dsa::FN_DSA_LOGN_1024,
        )?,
        _ => return Err(Unsupported),
    };
    Ok(if verified {
        MatchesEmbeddedKey
    } else {
        SignatureMismatch
    })
}
