// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! XAdES v1.3.2 (`SigningCertificateV2` and `IssuerSerialV2`) observations for XML signatures.
//! Observations are strictly unauthenticated metadata comparisons and do not establish trust.

use sha2::{Digest, Sha256, Sha384, Sha512};
use x509_cert::{
    Certificate,
    der::{Decode, Encode, Reader, SliceReader},
    ext::pkix::name::{GeneralName, GeneralNames},
    serial_number::SerialNumber,
};

use crate::xml::{Document, NodeId};

use super::{NS_DSIG, decode_strict_base64};

pub const XADES_NS: &str = "http://uri.etsi.org/01903/v1.3.2#";
pub const XADES_SIGNED_PROPERTIES_TYPE: &str = "http://uri.etsi.org/01903#SignedProperties";

/// Unauthenticated digest comparison for an embedded `SigningCertificateV2` claim.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum XadesDigest {
    /// Weak SHA-1 diagnostic only; not evidence of security.
    LegacySha1 { matches: bool },
    Matches,
    Differs,
    Unsupported,
}

/// Exact DER name and serial comparisons only; not an identity verdict.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum XadesIssuerSerial {
    Absent,
    Compared { issuer_der_equal: bool, serial_equal: bool },
    Unsupported,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct XadesObservations {
    pub certificate_digest: XadesDigest,
    pub issuer_serial: XadesIssuerSerial,
}

pub(crate) fn inspect_signed_properties(doc: &Document, properties: NodeId, certificate: &[u8]) -> XadesObservations {
    XadesObservations {
        certificate_digest: inspect_xades_certificate_digest(doc, properties, certificate),
        issuer_serial: inspect_xades_issuer_serial(doc, properties, certificate),
    }
}

fn xades_children(doc: &Document, parent: NodeId, name: &str) -> Vec<NodeId> {
    doc.elements(parent)
        .filter(|&n| doc.namespace(n) == Some(XADES_NS) && doc.local_name(n) == name)
        .collect()
}

/// Compare the first XAdES `SigningCertificateV2` `CertDigest` to the embedded
/// certificate bytes. Neither the property nor the certificate is trusted.
pub(crate) fn inspect_xades_certificate_digest(doc: &Document, properties: NodeId, certificate: &[u8]) -> XadesDigest {
    let signed = xades_children(doc, properties, "SignedSignatureProperties");
    if signed.len() != 1 {
        return XadesDigest::Unsupported;
    }
    let signing = xades_children(doc, signed[0], "SigningCertificateV2");
    if signing.len() != 1 {
        return XadesDigest::Unsupported;
    }
    let certs: Vec<_> = doc.elements(signing[0]).collect();
    if certs.is_empty()
        || certs
            .iter()
            .any(|&n| doc.namespace(n) != Some(XADES_NS) || doc.local_name(n) != "Cert")
    {
        return XadesDigest::Unsupported;
    }
    let digests = xades_children(doc, certs[0], "CertDigest");
    if digests.len() != 1 {
        return XadesDigest::Unsupported;
    }
    let fields: Vec<_> = doc.elements(digests[0]).collect();
    if fields.len() != 2
        || doc.namespace(fields[0]) != Some(NS_DSIG)
        || doc.local_name(fields[0]) != "DigestMethod"
        || doc.namespace(fields[1]) != Some(NS_DSIG)
        || doc.local_name(fields[1]) != "DigestValue"
        || fields.iter().any(|&n| doc.elements(n).next().is_some())
    {
        return XadesDigest::Unsupported;
    }
    let Some(expected) = decode_strict_base64(&doc.text(fields[1])) else {
        return XadesDigest::Unsupported;
    };
    match doc.attr(fields[0], "Algorithm") {
        Some("http://www.w3.org/2000/09/xmldsig#sha1") => {
            XadesDigest::LegacySha1 { matches: sha1::Sha1::digest(certificate).as_slice() == expected }
        }
        Some("http://www.w3.org/2001/04/xmlenc#sha256") => {
            if Sha256::digest(certificate).as_slice() == expected {
                XadesDigest::Matches
            } else {
                XadesDigest::Differs
            }
        }
        Some("http://www.w3.org/2001/04/xmldsig-more#sha384") => {
            if Sha384::digest(certificate).as_slice() == expected {
                XadesDigest::Matches
            } else {
                XadesDigest::Differs
            }
        }
        Some("http://www.w3.org/2001/04/xmlenc#sha512") => {
            if Sha512::digest(certificate).as_slice() == expected {
                XadesDigest::Matches
            } else {
                XadesDigest::Differs
            }
        }
        _ => XadesDigest::Unsupported,
    }
}

/// Compare the first XAdES `IssuerSerialV2` against the embedded certificate.
/// Name comparison is byte-exact DER, not RFC 5280 name matching.
pub(crate) fn inspect_xades_issuer_serial(doc: &Document, properties: NodeId, certificate: &[u8]) -> XadesIssuerSerial {
    let signed = xades_children(doc, properties, "SignedSignatureProperties");
    if signed.len() != 1 {
        return XadesIssuerSerial::Unsupported;
    }
    let signing = xades_children(doc, signed[0], "SigningCertificateV2");
    if signing.len() != 1 {
        return XadesIssuerSerial::Unsupported;
    }
    let certs: Vec<_> = doc.elements(signing[0]).collect();
    if certs.is_empty()
        || certs
            .iter()
            .any(|&n| doc.namespace(n) != Some(XADES_NS) || doc.local_name(n) != "Cert")
    {
        return XadesIssuerSerial::Unsupported;
    }
    let fields = xades_children(doc, certs[0], "IssuerSerialV2");
    if fields.is_empty() {
        return XadesIssuerSerial::Absent;
    }
    if fields.len() != 1 || doc.elements(fields[0]).next().is_some() {
        return XadesIssuerSerial::Unsupported;
    }
    let text = doc.text(fields[0]);
    let compacted_len = text.bytes().filter(|b| !matches!(b, b'\t' | b'\n' | b'\r' | b' ')).count();
    if compacted_len > (64 * 1024_usize).div_ceil(3) * 4 {
        return XadesIssuerSerial::Unsupported;
    }
    let Some(bytes) = decode_strict_base64(&text).filter(|v| v.len() <= 64 * 1024) else {
        return XadesIssuerSerial::Unsupported;
    };
    let parsed = (|| -> x509_cert::der::Result<_> {
        let mut reader = SliceReader::new(&bytes)?;
        let fields = reader.sequence(|r| Ok((GeneralNames::decode(r)?, SerialNumber::decode(r)?)))?;
        reader.finish(fields)
    })();
    let Ok((names, serial)) = parsed else {
        return XadesIssuerSerial::Unsupported;
    };
    let [GeneralName::DirectoryName(name)] = names.as_slice() else {
        return XadesIssuerSerial::Unsupported;
    };
    let Ok(cert) = Certificate::from_der(certificate) else {
        return XadesIssuerSerial::Unsupported;
    };
    let (Ok(expected), Ok(actual)) = (name.to_der(), cert.tbs_certificate.issuer.to_der()) else {
        return XadesIssuerSerial::Unsupported;
    };
    XadesIssuerSerial::Compared {
        issuer_der_equal: expected == actual,
        serial_equal: serial == cert.tbs_certificate.serial_number,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Package;

    #[test]
    fn xades_certificate_digest_uses_first_v2_certificate_and_fails_closed() {
        let source = r#"<x:SignedProperties xmlns:x="http://uri.etsi.org/01903/v1.3.2#" xmlns:d="http://www.w3.org/2000/09/xmldsig#"><x:SignedSignatureProperties><x:SigningCertificateV2><x:Cert><x:CertDigest><d:DigestMethod Algorithm="http://www.w3.org/2001/04/xmlenc#sha256"/><d:DigestValue>A9Zt0Ig1wco/EozOrNHzGslBYwlrIPRFroQoW8CDLXI=</d:DigestValue></x:CertDigest></x:Cert><x:Cert><x:CertDigest/></x:Cert></x:SigningCertificateV2></x:SignedSignatureProperties></x:SignedProperties>"#;
        let inspect = |xml: &str, cert: &[u8]| {
            let doc = Document::parse(xml.as_bytes()).unwrap();
            let root = doc.root_element().unwrap();
            inspect_xades_certificate_digest(&doc, root, cert)
        };
        assert_eq!(inspect(source, b"certificate"), XadesDigest::Matches);
        assert_eq!(inspect(source, b"different"), XadesDigest::Differs);
        let weak = source
            .replace("http://www.w3.org/2001/04/xmlenc#sha256", "http://www.w3.org/2000/09/xmldsig#sha1")
            .replace("A9Zt0Ig1wco/EozOrNHzGslBYwlrIPRFroQoW8CDLXI=", "c1rVccGJ17qERkv0qfHSKAF1sSg=");
        assert_eq!(inspect(&weak, b"certificate"), XadesDigest::LegacySha1 { matches: true });
        assert_eq!(inspect(&weak, b"different"), XadesDigest::LegacySha1 { matches: false });
        for bad in [
            source.replace("SigningCertificateV2", "SigningCertificate"),
            source.replace("http://www.w3.org/2001/04/xmlenc#sha256", "urn:unknown"),
            source.replace("A9Zt0Ig1wco/EozOrNHzGslBYwlrIPRFroQoW8CDLXI=", "not-base64!"),
            source.replace("<x:CertDigest/>", "<d:CertDigest/>"),
        ] {
            if bad.contains("<d:CertDigest/>") {
                assert_eq!(inspect(&bad, b"certificate"), XadesDigest::Matches);
            } else {
                assert_eq!(inspect(&bad, b"certificate"), XadesDigest::Unsupported);
            }
        }
        let duplicate = source.replace("<x:SigningCertificateV2>", "<x:SigningCertificateV2/><x:SigningCertificateV2>");
        assert_eq!(inspect(&duplicate, b"certificate"), XadesDigest::Unsupported);
    }

    #[test]
    fn xades_issuer_serial_compares_only_exact_der_name_and_serial() {
        let pkg = Package::open(include_bytes!("../../tests/fixtures/signatures/xades-issuer-serial-synthetic.docx").to_vec()).unwrap();
        let part = "_xmlsignatures/sig1.xml";
        let xml = String::from_utf8(pkg.read(part).unwrap()).unwrap();
        let cert = super::super::pki::extract_single_embedded_certificate(&pkg, part).unwrap();
        let inspect = |source: &str| {
            let doc = Document::parse(source.as_bytes()).unwrap();
            let root = doc.root_element().unwrap();
            let props = doc
                .descendants(root)
                .into_iter()
                .find(|&n| doc.is_element(n) && doc.namespace(n) == Some(XADES_NS) && doc.local_name(n) == "SignedProperties")
                .unwrap();
            inspect_xades_issuer_serial(&doc, props, &cert)
        };
        assert_eq!(inspect(&xml), XadesIssuerSerial::Compared { issuer_der_equal: true, serial_equal: true });
        let start_tag = "<xades:IssuerSerialV2>";
        let end_tag = "</xades:IssuerSerialV2>";
        let start = xml.find(start_tag).unwrap() + start_tag.len();
        let end = xml[start..].find(end_tag).unwrap() + start;
        for (bytes, expected) in [
            (include_bytes!("../../tests/fixtures/signatures/xades-wrong-issuer.der").as_slice(), XadesIssuerSerial::Compared { issuer_der_equal: false, serial_equal: true }),
            (include_bytes!("../../tests/fixtures/signatures/xades-wrong-serial.der").as_slice(), XadesIssuerSerial::Compared { issuer_der_equal: true, serial_equal: false }),
            (include_bytes!("../../tests/fixtures/signatures/xades-multiple-names.der").as_slice(), XadesIssuerSerial::Unsupported),
            (b"bad".as_slice(), XadesIssuerSerial::Unsupported),
        ] {
            let changed = format!("{}{}{}", &xml[..start], crate::base64::encode(bytes), &xml[end..]);
            assert_eq!(inspect(&changed), expected);
        }
        let encoded = &xml[start..end];
        assert_eq!(inspect(&xml.replace(encoded, "not-base64!")), XadesIssuerSerial::Unsupported);
        assert_eq!(inspect(&xml.replace(encoded, &crate::base64::encode(&vec![0; 64 * 1024 + 1]))), XadesIssuerSerial::Unsupported);
        let mut trailing = crate::base64::decode(encoded).unwrap();
        trailing.push(0);
        assert_eq!(inspect(&xml.replace(encoded, &crate::base64::encode(&trailing))), XadesIssuerSerial::Unsupported);
        let full = format!("{start_tag}{encoded}{end_tag}");
        assert_eq!(inspect(&xml.replace(&full, "")), XadesIssuerSerial::Absent);
        assert_eq!(inspect(&xml.replace(&full, &format!("{full}{full}"))), XadesIssuerSerial::Unsupported);
    }
}
