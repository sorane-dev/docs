// SPDX-License-Identifier: AGPL-3.0-only
//! Read CAdES evidence attributes from an already decoded CMS SignerInfo.

use cms::content_info::ContentInfo;
use der::{
    Encode, Sequence,
    asn1::{Any, ObjectIdentifier},
};
use x509_cert::{Certificate, attr::Attributes, crl::CertificateList};
use x509_ocsp::BasicOcspResponse;

use super::{Kind, Object, SIGNED_DATA, basic_ocsp, certificate, content_info_at_depth, crl};

const SIGNATURE_TIMESTAMP: ObjectIdentifier =
    ObjectIdentifier::new_unwrap("1.2.840.113549.1.9.16.2.14");
const ARCHIVE_TIMESTAMP_V2: ObjectIdentifier =
    ObjectIdentifier::new_unwrap("1.2.840.113549.1.9.16.2.48");
const ARCHIVE_TIMESTAMP_V3: ObjectIdentifier = ObjectIdentifier::new_unwrap("0.4.0.1733.2.4");
const CERT_VALUES: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.113549.1.9.16.2.23");
const REVOCATION_VALUES: ObjectIdentifier =
    ObjectIdentifier::new_unwrap("1.2.840.113549.1.9.16.2.24");

const MAX_ATTRIBUTE_EVIDENCE: usize = 8;

// RFC 5126 annex A uses EXPLICIT TAGS. Accept the observed implicit
// encoding for inspection, with an annotation in the report.
#[derive(Sequence)]
struct ExplicitRevocationValues {
    #[asn1(context_specific = "0", tag_mode = "EXPLICIT", optional = "true")]
    crls: Option<Vec<CertificateList>>,
    #[asn1(context_specific = "1", tag_mode = "EXPLICIT", optional = "true")]
    responses: Option<Vec<BasicOcspResponse>>,
    #[asn1(context_specific = "2", tag_mode = "EXPLICIT", optional = "true")]
    other: Option<OtherRevocationValues>,
}

#[derive(Sequence)]
struct RevocationValues {
    #[asn1(context_specific = "0", tag_mode = "IMPLICIT", optional = "true")]
    crls: Option<Vec<CertificateList>>,
    #[asn1(context_specific = "1", tag_mode = "IMPLICIT", optional = "true")]
    responses: Option<Vec<BasicOcspResponse>>,
    #[asn1(context_specific = "2", tag_mode = "IMPLICIT", optional = "true")]
    other: Option<OtherRevocationValues>,
}

#[derive(Sequence)]
struct OtherRevocationValues {
    format: ObjectIdentifier,
    values: Any,
}

pub(super) fn append_evidence(object: &mut Object, attrs: &Attributes, depth: usize) {
    for attribute in attrs.iter().take(super::MAX_ROWS) {
        let remaining = MAX_ATTRIBUTE_EVIDENCE.saturating_sub(object.embedded.len());
        if remaining == 0 {
            return;
        }
        let source = match attribute.oid {
            SIGNATURE_TIMESTAMP => "CMS signature timestamp",
            ARCHIVE_TIMESTAMP_V2 => "CAdES archive timestamp V2",
            ARCHIVE_TIMESTAMP_V3 => "CAdES archive timestamp V3",
            CERT_VALUES => "CAdES certValues",
            REVOCATION_VALUES => "CAdES revocationValues",
            _ => continue,
        };
        for value in attribute.values.iter().take(remaining) {
            let remaining = MAX_ATTRIBUTE_EVIDENCE.saturating_sub(object.embedded.len());
            if remaining == 0 {
                break;
            }
            match attribute.oid {
                CERT_VALUES => {
                    let certificates = value
                        .decode_as::<Vec<Certificate>>()
                        .or_else(|_| value.decode_as::<Certificate>().map(|cert| vec![cert]));
                    if let Ok(certificates) = certificates {
                        for cert in certificates.iter().take(remaining) {
                            if let Ok(der) = cert.to_der() {
                                object.embedded.push(certificate(cert, &der, source));
                            }
                        }
                    }
                }
                REVOCATION_VALUES => append_revocations(object, value, remaining),
                _ if depth < 2 => {
                    if let Ok(token) = value.decode_as::<ContentInfo>()
                        && token.content_type == SIGNED_DATA
                    {
                        object.embedded.push(content_info_at_depth(
                            token,
                            encoded_size(value),
                            source,
                            depth + 1,
                        ));
                    }
                }
                _ => {}
            }
        }
    }
}

fn append_revocations(object: &mut Object, value: &Any, remaining: usize) {
    let values = if let Ok(explicit) = value.decode_as::<ExplicitRevocationValues>() {
        RevocationValues {
            crls: explicit.crls,
            responses: explicit.responses,
            other: explicit.other,
        }
    } else if let Ok(implicit) = value.decode_as::<RevocationValues>() {
        object
            .warnings
            .push("CAdES revocationValues uses implicit tags".into());
        implicit
    } else {
        object
            .warnings
            .push("Could not decode CAdES revocationValues".into());
        return;
    };
    let start = object.embedded.len();
    for value in values.crls.into_iter().flatten().take(remaining) {
        let size = encoded_size(&value);
        let mut item = crl(value, size, None, 0);
        item.source = "CAdES revocationValues · CRL".into();
        object.embedded.push(item);
    }
    for value in values
        .responses
        .into_iter()
        .flatten()
        .take(remaining - (object.embedded.len() - start))
    {
        let size = encoded_size(&value);
        let mut item = Object::new(
            Kind::OcspResponse,
            "CAdES revocationValues · BasicOCSPResponse",
            size,
        );
        basic_ocsp(value, &mut item);
        object.embedded.push(item);
    }
    if let Some(other) = values.other {
        object.field(
            "CAdES other revocation format",
            super::oid_label(other.format),
        );
    }
}

fn encoded_size(value: &impl Encode) -> usize {
    value
        .encoded_len()
        .ok()
        .and_then(|length| usize::try_from(length).ok())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use der::Decode;
    use x509_ocsp::OcspResponse;

    #[test]
    fn decodes_explicit_and_implicit_cades_revocation_values() {
        let fixture =
            include_bytes!("../../../../ibis-ooxml/tests/fixtures/signatures/ocsp-good.der");
        let response = OcspResponse::from_der(fixture)
            .unwrap()
            .response_bytes
            .unwrap();
        let basic = BasicOcspResponse::from_der(response.response.as_bytes()).unwrap();
        let explicit = ExplicitRevocationValues {
            crls: None,
            responses: Some(vec![basic.clone()]),
            other: None,
        };
        let implicit = RevocationValues {
            crls: None,
            responses: Some(vec![basic]),
            other: None,
        };
        for (value, warned) in [
            (Any::encode_from(&explicit).unwrap(), false),
            (Any::encode_from(&implicit).unwrap(), true),
        ] {
            let mut report = Object::new(Kind::Cms, "Synthetic CMS", 0);
            append_revocations(&mut report, &value, 1);
            assert_eq!(report.embedded[0].kind, Kind::OcspResponse);
            assert_eq!(!report.warnings.is_empty(), warned);
        }
    }
}
