// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Detached CMS signature-value inspection. Embedded certificates supply keys only.

use std::cell::OnceCell;

use cms::cert::CertificateChoices;
use cms::content_info::{CmsVersion, ContentInfo};
use cms::signed_data::{SignedAttributes, SignedData, SignerIdentifier, SignerInfo};
use sha2::{Digest, Sha256, Sha384, Sha512};
use x509_cert::der::asn1::{Any, ObjectIdentifier, OctetString};
use x509_cert::der::{Decode, Encode, Reader, Sequence, SliceReader, Tag, Tagged};
use x509_cert::ext::pkix::SubjectKeyIdentifier;
use x509_cert::spki::{AlgorithmIdentifierOwned, SubjectPublicKeyInfoOwned};

const DATA: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.113549.1.7.1");
const SIGNED_DATA: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.113549.1.7.2");
const CONTENT_TYPE: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.113549.1.9.3");
const MESSAGE_DIGEST: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.113549.1.9.4");
const ALGORITHM_PROTECTION: ObjectIdentifier =
    ObjectIdentifier::new_unwrap("1.2.840.113549.1.9.52");
const SHA256: ObjectIdentifier = ObjectIdentifier::new_unwrap("2.16.840.1.101.3.4.2.1");
const SHA384: ObjectIdentifier = ObjectIdentifier::new_unwrap("2.16.840.1.101.3.4.2.2");
const SHA512: ObjectIdentifier = ObjectIdentifier::new_unwrap("2.16.840.1.101.3.4.2.3");
const RSA: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.113549.1.1.1");
const RSA_SHA256: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.113549.1.1.11");
const RSA_SHA384: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.113549.1.1.12");
const RSA_SHA512: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.113549.1.1.13");
const EC: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.10045.2.1");
const ECDSA_SHA256: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.10045.4.3.2");
const ECDSA_SHA384: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.10045.4.3.3");
const P256: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.10045.3.1.7");
const P384: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.3.132.0.34");
const ML_DSA_87: ObjectIdentifier = ObjectIdentifier::new_unwrap("2.16.840.1.101.3.4.3.19");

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

pub(crate) fn inspect(cms: &[u8], content: [&[u8]; 2]) -> CmsInspection {
    // PDF producers reserve space in the Contents string and pad the DER with zeros.
    // Keep the DER length authoritative, including any zero bytes inside the value.
    const MAX_CONTENTS_LEN: usize = 1024 * 1024;
    const MAX_SIGNERS: usize = 16;
    let Ok(mut reader) = SliceReader::new(cms) else {
        return CmsInspection::Malformed;
    };
    if cms.len() > MAX_CONTENTS_LEN {
        return CmsInspection::Unsupported;
    }
    let Ok(info) = ContentInfo::decode(&mut reader) else {
        return CmsInspection::Malformed;
    };
    let Ok(padding) = reader.read_slice(reader.remaining_len()) else {
        return CmsInspection::Malformed;
    };
    if padding.iter().any(|&byte| byte != 0) {
        return CmsInspection::Malformed;
    }
    if info.content_type != SIGNED_DATA {
        return CmsInspection::Unsupported;
    }
    let Ok(data) = info.content.decode_as::<SignedData>() else {
        return CmsInspection::Malformed;
    };
    // The decoder may normalize SET OF order. Do not silently verify a
    // different DER encoding of signed attributes.
    if data
        .to_der()
        .ok()
        .zip(info.content.to_der().ok())
        .is_none_or(|(decoded, original)| decoded != original)
    {
        return CmsInspection::Malformed;
    }
    if data.encap_content_info.econtent_type != DATA || data.encap_content_info.econtent.is_some() {
        return CmsInspection::Unsupported;
    }
    if data.signer_infos.0.is_empty() {
        return CmsInspection::Malformed;
    }
    if data.signer_infos.0.len() > MAX_SIGNERS {
        return CmsInspection::Unsupported;
    }
    let digests = ContentDigests {
        content,
        sha256: OnceCell::new(),
        sha384: OnceCell::new(),
        sha512: OnceCell::new(),
    };
    CmsInspection::Signers(
        data.signer_infos
            .0
            .iter()
            .map(|signer| CmsSigner {
                signature_oid: signer.signature_algorithm.oid.to_string(),
                digest_oid: signer.digest_alg.oid.to_string(),
                signature_name: match signer.signature_algorithm.oid {
                    RSA | RSA_SHA256 | RSA_SHA384 | RSA_SHA512 => Some("RSA PKCS #1 v1.5"),
                    ECDSA_SHA256 | ECDSA_SHA384 => Some("ECDSA"),
                    ML_DSA_87 => Some("ML-DSA-87"),
                    _ => None,
                },
                digest_name: match signer.digest_alg.oid {
                    SHA256 => Some("SHA-256"),
                    SHA384 => Some("SHA-384"),
                    SHA512 => Some("SHA-512"),
                    _ => None,
                },
                status: inspect_signer(&data, signer, &digests),
            })
            .collect(),
    )
}

struct ContentDigests<'a> {
    content: [&'a [u8]; 2],
    sha256: OnceCell<[u8; 32]>,
    sha384: OnceCell<[u8; 48]>,
    sha512: OnceCell<[u8; 64]>,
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

fn attribute(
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

fn null_or_absent(algorithm: &AlgorithmIdentifierOwned) -> bool {
    algorithm
        .parameters
        .as_ref()
        .is_none_or(|param| param.tag() == Tag::Null && param.value().is_empty())
}

fn same_digest(left: &AlgorithmIdentifierOwned, right: &AlgorithmIdentifierOwned) -> bool {
    left.oid == right.oid && null_or_absent(left) && null_or_absent(right)
}

fn inspect_signer(
    data: &SignedData,
    signer: &SignerInfo,
    digests: &ContentDigests<'_>,
) -> CmsSignerStatus {
    inspect_signer_inner(data, signer, digests).unwrap_or_else(|status| status)
}

fn inspect_signer_inner(
    data: &SignedData,
    signer: &SignerInfo,
    digests: &ContentDigests<'_>,
) -> Result<CmsSignerStatus, CmsSignerStatus> {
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
    let digest_oid = signer.digest_alg.oid;
    let content_digest: &[u8] = match digest_oid {
        SHA256 => digests
            .sha256
            .get_or_init(|| digest::<Sha256>(digests.content).into()),
        SHA384 => digests
            .sha384
            .get_or_init(|| digest::<Sha384>(digests.content).into()),
        SHA512 => digests
            .sha512
            .get_or_init(|| digest::<Sha512>(digests.content).into()),
        _ => return Err(Unsupported),
    };
    let attrs = signer.signed_attrs.as_ref().ok_or(Unsupported)?;
    if attribute(attrs, CONTENT_TYPE)?.and_then(|value| value.decode_as::<ObjectIdentifier>().ok())
        != Some(DATA)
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
            matches.then_some(&tbs.subject_public_key_info)
        });
    let key = candidates.next().ok_or(MissingOrAmbiguousCertificate)?;
    if candidates.next().is_some() {
        return Err(MissingOrAmbiguousCertificate);
    }
    let attrs_der = attrs.to_der().map_err(|_| Malformed)?;
    verify(signer, key, &attrs_der)
}

fn verify(
    signer: &SignerInfo,
    key: &SubjectPublicKeyInfoOwned,
    message: &[u8],
) -> Result<CmsSignerStatus, CmsSignerStatus> {
    use CmsSignerStatus::*;
    use p256::ecdsa::signature::Verifier;
    let signature = signer.signature.as_bytes();
    let key_bytes = key.subject_public_key.as_bytes().ok_or(Malformed)?;
    let alg = &signer.signature_algorithm;
    let digest = signer.digest_alg.oid;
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
        ML_DSA_87 => {
            if alg.parameters.is_some()
                || key.algorithm.oid != ML_DSA_87
                || key.algorithm.parameters.is_some()
            {
                return Err(Malformed);
            }
            if digest != SHA512 {
                return Err(Unsupported);
            }
            if signer.digest_alg.parameters.is_some() {
                return Err(Malformed);
            }
            let encoded = key_bytes.try_into().map_err(|_| Malformed)?;
            let key = ml_dsa::VerifyingKey::<ml_dsa::MlDsa87>::decode(&encoded);
            let sig =
                ml_dsa::Signature::<ml_dsa::MlDsa87>::try_from(signature).map_err(|_| Malformed)?;
            key.verify_with_context(message, b"", &sig)
        }
        _ => return Err(Unsupported),
    };
    Ok(if verified {
        MatchesEmbeddedKey
    } else {
        SignatureMismatch
    })
}
