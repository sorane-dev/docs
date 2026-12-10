// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Offline PKIX and revocation checks for a PDF's signature evidence.

use cms::cert::CertificateChoices;
use cms::revocation::RevocationInfoChoice;
use cms::signed_data::SignedData;
use rustls_pki_types::{
    AlgorithmIdentifier, CertificateDer, InvalidSignature, SignatureVerificationAlgorithm,
    UnixTime, alg_id,
};
use sha1::{Digest, Sha1};
use x509_cert::Certificate;
use x509_cert::certificate::Version;
use x509_cert::crl::RevokedCert;
use x509_cert::der::asn1::{Any, BitString, ObjectIdentifier};
use x509_cert::der::{Decode, Encode, Sequence, Tag};
use x509_cert::ext::Extensions;
use x509_cert::ext::pkix::{AuthorityKeyIdentifier, KeyUsage, SubjectKeyIdentifier};
use x509_cert::name::Name;
use x509_cert::spki::{AlgorithmIdentifierOwned, SubjectPublicKeyInfoOwned};
use x509_cert::time::Time;
use x509_ocsp::{BasicOcspResponse, CertStatus, OcspResponse, OcspResponseStatus, ResponderId};

use crate::PdfContainer;
use crate::cos::CosObj;
use crate::signature_cms::{self, CmsSignerStatus, ContentDigests};
use crate::xref::decode_stream_bytes_with_limit;

const OCSP_RESPONSE: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.3.6.1.5.5.7.16.2");
const OCSP_SIGNING: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.3.6.1.5.5.7.3.9");
const OCSP_NO_CHECK: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.3.6.1.5.5.7.48.1.5");
const BASIC_OCSP: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.3.6.1.5.5.7.48.1.1");
const DOCUMENT_SIGNING: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.3.6.1.5.5.7.3.36");
const TIMESTAMP_SIGNING: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.3.6.1.5.5.7.3.8");
const SHA1: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.3.14.3.2.26");
const AUTHORITY_KEY_IDENTIFIER: ObjectIdentifier = ObjectIdentifier::new_unwrap("2.5.29.35");
const CRL_NUMBER: ObjectIdentifier = ObjectIdentifier::new_unwrap("2.5.29.20");
const DELTA_CRL: ObjectIdentifier = ObjectIdentifier::new_unwrap("2.5.29.27");
const ISSUING_DISTRIBUTION_POINT: ObjectIdentifier = ObjectIdentifier::new_unwrap("2.5.29.28");
const CERTIFICATE_ISSUER: ObjectIdentifier = ObjectIdentifier::new_unwrap("2.5.29.29");

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CertificateTrust {
    #[default]
    NotChecked,
    Trusted,
    Untrusted,
    TimeInvalid,
    Invalid,
    Unsupported,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RevocationStatus {
    #[default]
    NotChecked,
    Unknown,
    Good,
    Revoked,
}

impl CertificateTrust {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NotChecked => "not_checked",
            Self::Trusted => "trusted",
            Self::Untrusted => "untrusted",
            Self::TimeInvalid => "time_invalid",
            Self::Invalid => "invalid",
            Self::Unsupported => "unsupported",
        }
    }
}

impl RevocationStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NotChecked => "not_checked",
            Self::Unknown => "unknown",
            Self::Good => "good",
            Self::Revoked => "revoked",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Evidence {
    pub trust: CertificateTrust,
    pub revocation: RevocationStatus,
    pub reference_unix_seconds: Option<u64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DssSummary {
    pub present: bool,
    pub certificates: usize,
    pub crls: usize,
    pub ocsp_responses: usize,
    pub unreadable: bool,
}

#[derive(Default, PartialEq, Eq)]
pub(crate) struct Dss {
    pub(crate) summary: DssSummary,
    certificates: Vec<Vec<u8>>,
    crls: Vec<Vec<u8>>,
    ocsp: Vec<Vec<u8>>,
}

pub(crate) fn read_dss(pdf: &mut PdfContainer) -> Dss {
    let mut dss = Dss::default();
    if pdf.is_encrypted() {
        return dss;
    }
    let Ok((_, catalog)) = pdf.catalog() else {
        return dss;
    };
    let Some(object) = catalog.get(b"DSS") else {
        return dss;
    };
    dss.summary.present = true;
    let Ok(CosObj::Dict(dict)) = pdf.deref(object) else {
        dss.summary.unreadable = true;
        return dss;
    };
    let mut remaining = 8 * 1024 * 1024;
    for (key, output) in [
        (b"Certs".as_slice(), &mut dss.certificates),
        (b"CRLs".as_slice(), &mut dss.crls),
        (b"OCSPs".as_slice(), &mut dss.ocsp),
    ] {
        let Some(array) = dict.get(key) else { continue };
        let Ok(CosObj::Array(items)) = pdf.deref(array) else {
            dss.summary.unreadable = true;
            continue;
        };
        if items.len() > 64 {
            dss.summary.unreadable = true;
        }
        for item in items.iter().take(64) {
            let Ok(CosObj::Stream { dict, data }) = pdf.deref(item) else {
                dss.summary.unreadable = true;
                continue;
            };
            match decode_stream_bytes_with_limit(
                &dict,
                &data,
                pdf.raw_bytes(),
                remaining.min(1024 * 1024),
            ) {
                Ok(bytes) if !bytes.is_empty() => {
                    remaining -= bytes.len();
                    output.push(bytes);
                }
                _ => dss.summary.unreadable = true,
            }
        }
    }
    dss.summary.certificates = dss.certificates.len();
    dss.summary.crls = dss.crls.len();
    dss.summary.ocsp_responses = dss.ocsp.len();
    dss
}

pub(crate) struct ValidationPolicy<'a> {
    pub roots: &'a [Vec<u8>],
    pub reference: Option<u64>,
    pub dss: &'a Dss,
}

impl ValidationPolicy<'_> {
    pub(crate) fn evaluate(
        &self,
        cms: &SignedData,
        cert: &Certificate,
        timestamp: Option<u64>,
        tsa: bool,
    ) -> Evidence {
        let reference = timestamp.or(self.reference);
        let mut evidence = Evidence {
            reference_unix_seconds: reference,
            ..Evidence::default()
        };
        let Some(reference) = reference else {
            return evidence;
        };
        if self.roots.is_empty() {
            return evidence;
        }
        evidence.trust = CertificateTrust::Invalid;
        let Some(path) = self.path(cms, cert, reference, tsa, &mut evidence.trust) else {
            return evidence;
        };
        evidence.revocation = self.revocation(cms, &path, reference);
        evidence
    }

    fn path(
        &self,
        cms: &SignedData,
        cert: &Certificate,
        reference: u64,
        tsa: bool,
        status: &mut CertificateTrust,
    ) -> Option<Vec<Certificate>> {
        let usage = cert.tbs_certificate.get::<KeyUsage>().ok()?;
        if usage.is_some_and(|(_, usage)| {
            !usage.digital_signature() && (tsa || !usage.non_repudiation())
        }) {
            return None;
        }
        let cert_der = CertificateDer::from(cert.to_der().ok()?);
        let leaf = webpki::EndEntityCert::try_from(&cert_der).ok()?;
        let roots: Vec<_> = self
            .roots
            .iter()
            .map(|der| CertificateDer::from(der.as_slice()))
            .collect();
        let anchors = roots
            .iter()
            .map(webpki::anchor_from_trusted_cert)
            .collect::<Result<Vec<_>, _>>()
            .ok()?;
        let presented = cms
            .certificates
            .iter()
            .flat_map(|set| set.0.iter())
            .filter_map(|choice| {
                let CertificateChoices::Certificate(candidate) = choice else {
                    return None;
                };
                (candidate != cert)
                    .then(|| candidate.to_der().ok())
                    .flatten()
            })
            .map(CertificateDer::from)
            .chain(
                self.dss
                    .certificates
                    .iter()
                    .map(|der| CertificateDer::from(der.as_slice())),
            )
            .take(128)
            .collect::<Vec<_>>();
        let purpose = if tsa {
            webpki::KeyUsage::required(TIMESTAMP_SIGNING.as_bytes())
        } else {
            webpki::KeyUsage::required_if_present(DOCUMENT_SIGNING.as_bytes())
        };
        let verified = leaf.verify_for_usage(
            ALGORITHMS,
            &anchors,
            &presented,
            UnixTime::since_unix_epoch(std::time::Duration::from_secs(reference)),
            purpose,
            None,
            None,
        );
        let path = match verified {
            Ok(path) => path,
            Err(error) => {
                *status = match error {
                    webpki::Error::UnknownIssuer => CertificateTrust::Untrusted,
                    webpki::Error::CertExpired { .. } | webpki::Error::CertNotValidYet { .. } => {
                        CertificateTrust::TimeInvalid
                    }
                    webpki::Error::UnsupportedSignatureAlgorithmContext(_)
                    | webpki::Error::UnsupportedSignatureAlgorithmForPublicKeyContext(_) => {
                        CertificateTrust::Unsupported
                    }
                    _ => CertificateTrust::Invalid,
                };
                return None;
            }
        };
        let index = anchors
            .iter()
            .position(|anchor| std::ptr::eq(anchor, path.anchor()))?;
        let mut chain = vec![cert.clone()];
        for intermediate in path.intermediate_certificates() {
            chain.push(Certificate::from_der(intermediate.der().as_ref()).ok()?);
        }
        chain.push(Certificate::from_der(roots[index].as_ref()).ok()?);
        *status = CertificateTrust::Trusted;
        Some(chain)
    }

    fn revocation(
        &self,
        cms: &SignedData,
        path: &[Certificate],
        reference: u64,
    ) -> RevocationStatus {
        let mut crls = self
            .dss
            .crls
            .iter()
            .filter_map(|der| Crl::from_der(der).ok())
            .collect::<Vec<_>>();
        let mut ocsp = self
            .dss
            .ocsp
            .iter()
            .filter_map(|der| decode_ocsp(der))
            .collect::<Vec<_>>();
        for item in cms
            .crls
            .iter()
            .flat_map(|choices| choices.0.iter())
            .take(64)
        {
            match item {
                RevocationInfoChoice::Crl(crl) => {
                    if let Ok(der) = crl.to_der()
                        && let Ok(crl) = Crl::from_der(&der)
                    {
                        crls.push(crl);
                    }
                }
                RevocationInfoChoice::Other(response)
                    if response.other_format.oid == OCSP_RESPONSE =>
                {
                    if let Ok(der) = response.other.to_der()
                        && let Some(response) = decode_ocsp(&der)
                    {
                        ocsp.push(response);
                    }
                }
                _ => {}
            }
        }
        let mut complete = true;
        for pair in path.windows(2) {
            let (cert, issuer) = (&pair[0], &pair[1]);
            let mut covered = false;
            for status in crls
                .iter()
                .filter_map(|crl| crl_status(crl, cert, issuer, reference))
                .chain(
                    ocsp.iter()
                        .filter_map(|response| ocsp_status(response, cert, issuer, reference)),
                )
            {
                if status == RevocationStatus::Revoked {
                    return status;
                }
                covered |= status == RevocationStatus::Good;
            }
            complete &= covered;
        }
        if complete {
            RevocationStatus::Good
        } else {
            RevocationStatus::Unknown
        }
    }
}

#[derive(Debug)]
struct Algorithm {
    key: AlgorithmIdentifier,
    signature: AlgorithmIdentifier,
}

const fn slh_dsa_alg_id(last_arc: u8) -> AlgorithmIdentifier {
    // DER OID 2.16.840.1.101.3.4.3.<last_arc> without parameters.
    // `rustls-pki-types` AlgorithmIdentifier::from_slice expects the inner DER bytes (without outer SEQUENCE tag/len).
    match last_arc {
        20 => AlgorithmIdentifier::from_slice(&[0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x03, 20]),
        21 => AlgorithmIdentifier::from_slice(&[0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x03, 21]),
        22 => AlgorithmIdentifier::from_slice(&[0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x03, 22]),
        23 => AlgorithmIdentifier::from_slice(&[0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x03, 23]),
        24 => AlgorithmIdentifier::from_slice(&[0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x03, 24]),
        25 => AlgorithmIdentifier::from_slice(&[0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x03, 25]),
        26 => AlgorithmIdentifier::from_slice(&[0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x03, 26]),
        27 => AlgorithmIdentifier::from_slice(&[0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x03, 27]),
        28 => AlgorithmIdentifier::from_slice(&[0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x03, 28]),
        29 => AlgorithmIdentifier::from_slice(&[0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x03, 29]),
        30 => AlgorithmIdentifier::from_slice(&[0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x03, 30]),
        _ => AlgorithmIdentifier::from_slice(&[0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x03, 31]),
    }
}

const SLH_DSA_SHA2_128S: AlgorithmIdentifier = slh_dsa_alg_id(20);
const SLH_DSA_SHA2_128F: AlgorithmIdentifier = slh_dsa_alg_id(21);
const SLH_DSA_SHA2_192S: AlgorithmIdentifier = slh_dsa_alg_id(22);
const SLH_DSA_SHA2_192F: AlgorithmIdentifier = slh_dsa_alg_id(23);
const SLH_DSA_SHA2_256S: AlgorithmIdentifier = slh_dsa_alg_id(24);
const SLH_DSA_SHA2_256F: AlgorithmIdentifier = slh_dsa_alg_id(25);
const SLH_DSA_SHAKE_128S: AlgorithmIdentifier = slh_dsa_alg_id(26);
const SLH_DSA_SHAKE_128F: AlgorithmIdentifier = slh_dsa_alg_id(27);
const SLH_DSA_SHAKE_192S: AlgorithmIdentifier = slh_dsa_alg_id(28);
const SLH_DSA_SHAKE_192F: AlgorithmIdentifier = slh_dsa_alg_id(29);
const SLH_DSA_SHAKE_256S: AlgorithmIdentifier = slh_dsa_alg_id(30);
const SLH_DSA_SHAKE_256F: AlgorithmIdentifier = slh_dsa_alg_id(31);

const ALGORITHMS: &[&dyn SignatureVerificationAlgorithm] = &[
    &Algorithm {
        key: alg_id::RSA_ENCRYPTION,
        signature: alg_id::RSA_PKCS1_SHA256,
    },
    &Algorithm {
        key: alg_id::RSA_ENCRYPTION,
        signature: alg_id::RSA_PKCS1_SHA384,
    },
    &Algorithm {
        key: alg_id::RSA_ENCRYPTION,
        signature: alg_id::RSA_PKCS1_SHA512,
    },
    &Algorithm {
        key: alg_id::ECDSA_P256,
        signature: alg_id::ECDSA_SHA256,
    },
    &Algorithm {
        key: alg_id::ECDSA_P384,
        signature: alg_id::ECDSA_SHA384,
    },
    &Algorithm {
        key: alg_id::ML_DSA_44,
        signature: alg_id::ML_DSA_44,
    },
    &Algorithm {
        key: alg_id::ML_DSA_65,
        signature: alg_id::ML_DSA_65,
    },
    &Algorithm {
        key: alg_id::ML_DSA_87,
        signature: alg_id::ML_DSA_87,
    },
    &Algorithm {
        key: SLH_DSA_SHA2_128S,
        signature: SLH_DSA_SHA2_128S,
    },
    &Algorithm {
        key: SLH_DSA_SHA2_128F,
        signature: SLH_DSA_SHA2_128F,
    },
    &Algorithm {
        key: SLH_DSA_SHA2_192S,
        signature: SLH_DSA_SHA2_192S,
    },
    &Algorithm {
        key: SLH_DSA_SHA2_192F,
        signature: SLH_DSA_SHA2_192F,
    },
    &Algorithm {
        key: SLH_DSA_SHA2_256S,
        signature: SLH_DSA_SHA2_256S,
    },
    &Algorithm {
        key: SLH_DSA_SHA2_256F,
        signature: SLH_DSA_SHA2_256F,
    },
    &Algorithm {
        key: SLH_DSA_SHAKE_128S,
        signature: SLH_DSA_SHAKE_128S,
    },
    &Algorithm {
        key: SLH_DSA_SHAKE_128F,
        signature: SLH_DSA_SHAKE_128F,
    },
    &Algorithm {
        key: SLH_DSA_SHAKE_192S,
        signature: SLH_DSA_SHAKE_192S,
    },
    &Algorithm {
        key: SLH_DSA_SHAKE_192F,
        signature: SLH_DSA_SHAKE_192F,
    },
    &Algorithm {
        key: SLH_DSA_SHAKE_256S,
        signature: SLH_DSA_SHAKE_256S,
    },
    &Algorithm {
        key: SLH_DSA_SHAKE_256F,
        signature: SLH_DSA_SHAKE_256F,
    },
];

impl SignatureVerificationAlgorithm for Algorithm {
    fn public_key_alg_id(&self) -> AlgorithmIdentifier {
        self.key
    }
    fn signature_alg_id(&self) -> AlgorithmIdentifier {
        self.signature
    }

    fn verify_signature(
        &self,
        key: &[u8],
        message: &[u8],
        signature: &[u8],
    ) -> Result<(), InvalidSignature> {
        let decode =
            |id: AlgorithmIdentifier| -> Result<AlgorithmIdentifierOwned, InvalidSignature> {
                Any::new(Tag::Sequence, id.as_ref().to_vec())
                    .and_then(|any| any.decode_as())
                    .map_err(|_| InvalidSignature)
            };
        let key = SubjectPublicKeyInfoOwned {
            algorithm: decode(self.key)?,
            subject_public_key: BitString::from_bytes(key).map_err(|_| InvalidSignature)?,
        };
        verify_signature(&decode(self.signature)?, &key, message, signature)
            .then_some(())
            .ok_or(InvalidSignature)
    }
}

fn verify_signature(
    alg: &AlgorithmIdentifierOwned,
    key: &SubjectPublicKeyInfoOwned,
    message: &[u8],
    signature: &[u8],
) -> bool {
    signature_cms::signature_digest(alg.oid).is_some_and(|digest| {
        signature_cms::verify(alg, digest, key, message, signature)
            == Ok(CmsSignerStatus::MatchesEmbeddedKey)
    })
}

#[derive(Sequence)]
struct Crl {
    tbs_cert_list: TbsCrl,
    signature_algorithm: AlgorithmIdentifierOwned,
    signature: BitString,
}

#[derive(Sequence)]
struct TbsCrl {
    // RFC 5280 omits version for a V1 list.
    version: Option<Version>,
    signature: AlgorithmIdentifierOwned,
    issuer: Name,
    this_update: Time,
    next_update: Option<Time>,
    revoked_certificates: Option<Vec<RevokedCert>>,
    #[asn1(context_specific = "0", tag_mode = "EXPLICIT", optional = "true")]
    crl_extensions: Option<Extensions>,
}

fn crl_status(
    crl: &Crl,
    cert: &Certificate,
    issuer: &Certificate,
    reference: u64,
) -> Option<RevocationStatus> {
    let tbs = &crl.tbs_cert_list;
    let signer = &issuer.tbs_certificate;
    if tbs.version.is_some_and(|version| version != Version::V2)
        || (tbs.version.is_none()
            && (tbs.crl_extensions.is_some()
                || tbs
                    .revoked_certificates
                    .iter()
                    .flatten()
                    .any(|entry| entry.crl_entry_extensions.is_some())))
        || tbs.issuer != signer.subject
        || tbs.signature != crl.signature_algorithm
        || signer
            .get::<KeyUsage>()
            .ok()?
            .is_some_and(|(_, usage)| !usage.crl_sign())
        || reference < tbs.this_update.to_unix_duration().as_secs()
        || reference > tbs.next_update?.to_unix_duration().as_secs()
    {
        return None;
    }
    for extension in tbs.crl_extensions.iter().flatten() {
        match extension.extn_id {
            DELTA_CRL | ISSUING_DISTRIBUTION_POINT => return None,
            AUTHORITY_KEY_IDENTIFIER => {
                let aki = AuthorityKeyIdentifier::from_der(extension.extn_value.as_bytes()).ok()?;
                if aki.authority_cert_issuer.is_some() || aki.authority_cert_serial_number.is_some()
                {
                    return None;
                }
                if let Some(key) = aki.key_identifier
                    && signer
                        .get::<SubjectKeyIdentifier>()
                        .ok()?
                        .is_none_or(|(_, ski)| ski.0 != key)
                {
                    return None;
                }
            }
            CRL_NUMBER => {}
            _ if extension.critical => return None,
            _ => {}
        }
    }
    let message = tbs.to_der().ok()?;
    if !verify_signature(
        &crl.signature_algorithm,
        &signer.subject_public_key_info,
        &message,
        crl.signature.as_bytes()?,
    ) {
        return None;
    }
    for entry in tbs.revoked_certificates.iter().flatten() {
        if entry
            .crl_entry_extensions
            .iter()
            .flatten()
            .any(|ext| ext.critical || ext.extn_id == CERTIFICATE_ISSUER)
        {
            return None;
        }
        if entry.serial_number == cert.tbs_certificate.serial_number
            && entry.revocation_date.to_unix_duration().as_secs() <= reference
        {
            return Some(RevocationStatus::Revoked);
        }
    }
    Some(RevocationStatus::Good)
}

fn decode_ocsp(bytes: &[u8]) -> Option<BasicOcspResponse> {
    if let Ok(wrapper) = OcspResponse::from_der(bytes) {
        if wrapper.response_status != OcspResponseStatus::Successful {
            return None;
        }
        let response = wrapper.response_bytes?;
        if response.response_type != BASIC_OCSP {
            return None;
        }
        BasicOcspResponse::from_der(response.response.as_bytes()).ok()
    } else {
        BasicOcspResponse::from_der(bytes).ok()
    }
}

fn responder_key<'a>(
    response: &'a BasicOcspResponse,
    issuer: &'a Certificate,
    produced_at: u64,
) -> Option<&'a SubjectPublicKeyInfoOwned> {
    let matches_id = |certificate: &Certificate| {
        let tbs = &certificate.tbs_certificate;
        match &response.tbs_response_data.responder_id {
            ResponderId::ByName(name) => name == &tbs.subject,
            ResponderId::ByKey(hash) => tbs
                .subject_public_key_info
                .subject_public_key
                .as_bytes()
                .is_some_and(|key| hash.as_bytes() == &Sha1::digest(key)[..]),
        }
    };
    if matches_id(issuer) {
        return Some(&issuer.tbs_certificate.subject_public_key_info);
    }
    let issuer_der = CertificateDer::from(issuer.to_der().ok()?);
    let anchor = [webpki::anchor_from_trusted_cert(&issuer_der).ok()?];
    let time = UnixTime::since_unix_epoch(std::time::Duration::from_secs(produced_at));
    let mut responders = response
        .certs
        .iter()
        .flatten()
        .take(16)
        .filter(|candidate| {
            let tbs = &candidate.tbs_certificate;
            if tbs.issuer != issuer.tbs_certificate.subject || !matches_id(candidate) {
                return false;
            }
            let mut no_check = tbs
                .extensions
                .iter()
                .flatten()
                .filter(|ext| ext.extn_id == OCSP_NO_CHECK);
            if no_check
                .next()
                .is_none_or(|ext| ext.critical || ext.extn_value.as_bytes() != [5, 0])
                || no_check.next().is_some()
                || tbs.get::<KeyUsage>().map_or(true, |usage| {
                    usage.is_some_and(|(_, usage)| !usage.digital_signature())
                })
            {
                return false;
            }
            let Ok(der) = candidate.to_der() else {
                return false;
            };
            let der = CertificateDer::from(der);
            webpki::EndEntityCert::try_from(&der).is_ok_and(|leaf| {
                // RFC 6960 delegation is direct. The issuer was already established by the document chain.
                leaf.verify_for_usage(
                    ALGORITHMS,
                    &anchor,
                    &[],
                    time,
                    webpki::KeyUsage::required(OCSP_SIGNING.as_bytes()),
                    None,
                    None,
                )
                .is_ok()
            })
        });
    let responder = responders.next()?;
    responders
        .next()
        .is_none()
        .then_some(&responder.tbs_certificate.subject_public_key_info)
}

fn ocsp_status(
    response: &BasicOcspResponse,
    cert: &Certificate,
    issuer: &Certificate,
    reference: u64,
) -> Option<RevocationStatus> {
    let signer = &issuer.tbs_certificate;
    let tbs = &response.tbs_response_data;
    let key = signer
        .subject_public_key_info
        .subject_public_key
        .as_bytes()?;
    let key_hash = Sha1::digest(key);
    let produced_at = tbs.produced_at.0.to_unix_duration().as_secs();
    if produced_at > reference
        || tbs
            .response_extensions
            .iter()
            .flatten()
            .any(|extension| extension.critical)
    {
        return None;
    }
    let response_key = responder_key(response, issuer, produced_at)?;
    if !verify_signature(
        &response.signature_algorithm,
        response_key,
        &tbs.to_der().ok()?,
        response.signature.as_bytes()?,
    ) {
        return None;
    }
    let issuer_name = cert.tbs_certificate.issuer.to_der().ok()?;
    let name_digests = ContentDigests::new([&issuer_name, &[]]);
    let key_digests = ContentDigests::new([key, &[]]);
    let name_sha1 = Sha1::digest(&issuer_name);
    let mut result = None;
    for item in &tbs.responses {
        let id = &item.cert_id;
        if id.serial_number != cert.tbs_certificate.serial_number
            || !signature_cms::null_or_absent(&id.hash_algorithm)
        {
            continue;
        }
        let (name_hash, key_hash) = match id.hash_algorithm.oid {
            SHA1 => (&name_sha1[..], &key_hash[..]),
            oid => (name_digests.get(oid)?, key_digests.get(oid)?),
        };
        if id.issuer_name_hash.as_bytes() != name_hash || id.issuer_key_hash.as_bytes() != key_hash
        {
            continue;
        }
        if result.is_some()
            || item
                .single_extensions
                .iter()
                .flatten()
                .any(|ext| ext.critical)
        {
            return None;
        }
        let this_update = item.this_update.0.to_unix_duration().as_secs();
        let next_update = item.next_update?.0.to_unix_duration().as_secs();
        if this_update > produced_at || reference > next_update {
            return None;
        }
        result = Some(match &item.cert_status {
            CertStatus::Good(_) => RevocationStatus::Good,
            CertStatus::Revoked(info)
                if info.revocation_time.0.to_unix_duration().as_secs() <= reference =>
            {
                RevocationStatus::Revoked
            }
            _ => RevocationStatus::Unknown,
        });
    }
    result
}
