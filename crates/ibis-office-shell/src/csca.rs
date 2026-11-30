// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork (contributed under the ibisOffice CLA, https://github.com/ibisjp/ibis-office/issues/249)
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! The trust anchors of ePassport Passive Authentication: the Country Signing CAs (CSCA) of an ICAO master list, and
//! whether one of them issued a Document Signer certificate (DSC).
//!
//! The anchors come from the German master list the BSI publishes (`data/csca/`), built into the program the same way
//! on desktop, mobile and the browser: reading a passport then needs no network, and the browser build needs no
//! cross-origin fetch (the BSI's download has no CORS headers and is a zip). The file is pinned by its SHA-256.

use std::sync::OnceLock;

use ibis_doc_model::sha256;
use ibis_ooxml::signatures::inspect_certificate_link;

use crate::passport_signature::{valid_at, verify_certificate};
use x509_cert::Certificate;
use x509_cert::der::asn1::{AnyRef, ObjectIdentifier};
use x509_cert::der::{Decode, Encode, Reader, SliceReader, Tag, TagNumber, Tagged};

/// The German CSCA master list of 2026-10-01 (BSI), unmodified.
const BUNDLED_MASTER_LIST: &[u8] = include_bytes!("../data/csca/DE_ML_2026-10-01-11-50-52.ml");
/// SHA-256 of `BUNDLED_MASTER_LIST` (also in `data/csca/README.md`).
const BUNDLED_MASTER_LIST_SHA256: [u8; 32] = [
    0x2b, 0xc0, 0xf2, 0x8b, 0x35, 0xd8, 0x3f, 0x2f, 0xc2, 0xd1, 0x49, 0x5b, 0x1c, 0x71, 0x5a, 0xdd, 0x35, 0x8d, 0xfb,
    0x9b, 0xa3, 0x43, 0xe9, 0x78, 0x8b, 0xc2, 0x7a, 0x19, 0xce, 0xd1, 0x3a, 0x9f,
];

const SIGNED_DATA: &str = "1.2.840.113549.1.7.2";
/// `id-icao-cscaMasterList`.
const CSCA_MASTER_LIST: &str = "2.23.136.1.1.2";
const MAX_MASTER_LIST_BYTES: usize = 16 * 1024 * 1024;
const MAX_ANCHORS: usize = 10_000;

/// CSCA certificates trusted as anchors.
#[derive(Clone, Debug, Default)]
pub struct CscaStore {
    anchors: Vec<Anchor>,
}

#[derive(Clone, Debug)]
struct Anchor {
    /// The DER of the subject name, to find the anchors a DSC names as its issuer.
    subject: Vec<u8>,
    der: Vec<u8>,
}

impl CscaStore {
    /// The anchors of the bundled master list, read once. A list that does not match its pin gives no anchors, so
    /// nothing is anchored (fails closed).
    pub fn bundled() -> &'static CscaStore {
        static STORE: OnceLock<CscaStore> = OnceLock::new();
        STORE.get_or_init(|| {
            if sha256(BUNDLED_MASTER_LIST) != BUNDLED_MASTER_LIST_SHA256 {
                return CscaStore::default();
            }
            CscaStore::from_master_list(BUNDLED_MASTER_LIST).unwrap_or_default()
        })
    }

    /// The certificates of an ICAO master list (CMS `SignedData` holding a `CscaMasterList`). The list's own
    /// signature is not checked: the caller trusts where the list came from (the bundled one is pinned).
    pub fn from_master_list(master_list: &[u8]) -> Result<Self, String> {
        if master_list.len() > MAX_MASTER_LIST_BYTES {
            return Err("master list is too large".into());
        }
        let bad = |what: &str| format!("not an ICAO master list: {what}");
        let content_info = children(sequence(master_list).map_err(|_| bad("ContentInfo"))?)?;
        let [oid, wrapped, ..] = content_info.as_slice() else { return Err(bad("ContentInfo")) };
        if object_id(oid).as_deref() != Some(SIGNED_DATA) || wrapped.tag() != context(0) {
            return Err(bad("not SignedData"));
        }
        let signed_data = children(single(wrapped.value(), Tag::Sequence)?.value())?;
        let encap = signed_data
            .iter()
            .find(|part| part.tag() == Tag::Sequence)
            .ok_or_else(|| bad("encapContentInfo"))?;
        let encap = children(encap.value())?;
        let [kind, content, ..] = encap.as_slice() else { return Err(bad("encapContentInfo")) };
        if object_id(kind).as_deref() != Some(CSCA_MASTER_LIST) || content.tag() != context(0) {
            return Err(bad("not a CscaMasterList"));
        }
        let octets = single(content.value(), Tag::OctetString)?;
        let list = children(single(octets.value(), Tag::Sequence)?.value())?;
        let certificates = list.iter().find(|part| part.tag() == Tag::Set).ok_or_else(|| bad("certList"))?;
        let mut ders = Vec::new();
        for certificate in children(certificates.value())? {
            ders.push(certificate.to_der().map_err(|e| e.to_string())?);
        }
        Ok(Self::from_certificates(ders.iter().map(Vec::as_slice)))
    }

    /// Anchors from DER certificates; one that is not a certificate is left out.
    pub fn from_certificates<'a>(ders: impl IntoIterator<Item = &'a [u8]>) -> Self {
        let anchors = ders
            .into_iter()
            .filter_map(|der| {
                let certificate = Certificate::from_der(der).ok()?;
                let subject = certificate.tbs_certificate.subject.to_der().ok()?;
                Some(Anchor { subject, der: der.to_vec() })
            })
            .take(MAX_ANCHORS)
            .collect();
        Self { anchors }
    }

    pub fn len(&self) -> usize {
        self.anchors.len()
    }

    pub fn is_empty(&self) -> bool {
        self.anchors.is_empty()
    }

    /// Whether a CSCA of the store issued `dsc_der` and both are valid at `unix_seconds`: the CSCA's subject is the
    /// DSC's issuer (the same DER), it is a CA that may sign certificates, and its key verifies the DSC's signature
    /// (RSA PKCS#1 v1.5, RSASSA-PSS or ECDSA, see `passport_signature`). A self-signed DSC, one signed by another key
    /// under a CSCA's name, and an expired or not yet valid DSC or CSCA are not anchored. Revocation is not checked.
    pub fn anchors(&self, dsc_der: &[u8], unix_seconds: u64) -> bool {
        let Ok(dsc) = Certificate::from_der(dsc_der) else { return false };
        let Ok(issuer) = dsc.tbs_certificate.issuer.to_der() else { return false };
        if !valid_at(&dsc, unix_seconds) {
            return false;
        }
        // A document signer is issued by a CSCA, never by itself: a self-signed certificate is not anchored even when
        // the store happens to list it (a CSCA presented as its own DSC signs no documents).
        self.anchors.iter().filter(|anchor| anchor.subject == issuer && anchor.der != dsc_der).any(|anchor| {
            let Ok(csca) = Certificate::from_der(&anchor.der) else { return false };
            valid_at(&csca, unix_seconds)
                && inspect_certificate_link(dsc_der, &anchor.der).is_ok_and(|link| {
                    link.issuer_name_exact && link.issuer_ca == Some(true) && link.issuer_key_cert_sign != Some(false)
                })
                && verify_certificate(&dsc, &csca) == Some(true)
        })
    }
}

fn context(number: u8) -> Tag {
    Tag::ContextSpecific { constructed: true, number: TagNumber::new(number) }
}

pub(crate) fn object_id(any: &AnyRef<'_>) -> Option<String> {
    (any.tag() == Tag::ObjectIdentifier).then(|| ObjectIdentifier::from_bytes(any.value()).ok().map(|oid| oid.to_string()))?
}

/// The one element of `tag` that `bytes` is.
fn single(bytes: &[u8], tag: Tag) -> Result<AnyRef<'_>, String> {
    let any = AnyRef::from_der(bytes).map_err(|e| e.to_string())?;
    if any.tag() != tag {
        return Err(format!("expected {tag}, found {}", any.tag()));
    }
    Ok(any)
}

fn sequence(bytes: &[u8]) -> Result<&[u8], String> {
    Ok(single(bytes, Tag::Sequence)?.value())
}

/// The elements one after another in `bytes` (the content of a SEQUENCE or SET).
pub(crate) fn children(bytes: &[u8]) -> Result<Vec<AnyRef<'_>>, String> {
    let mut reader = SliceReader::new(bytes).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    while !reader.is_finished() {
        if out.len() > MAX_ANCHORS {
            return Err("too many elements".into());
        }
        out.push(AnyRef::decode(&mut reader).map_err(|e| e.to_string())?);
    }
    Ok(out)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/passport-pki");
    /// 2027-06-01, when every fixture certificate but the expired ones is valid.
    pub(crate) const NOW: u64 = 1_811_808_000;

    /// The certificates of the bundled master list.
    pub(crate) fn bundled_ders() -> Vec<Vec<u8>> {
        CscaStore::bundled().anchors.iter().map(|anchor| anchor.der.clone()).collect()
    }

    fn fixture(name: &str) -> Vec<u8> {
        std::fs::read(format!("{FIXTURES}/{name}")).unwrap()
    }

    #[test]
    fn the_bundled_master_list_is_read_and_has_japan() {
        assert_eq!(sha256(BUNDLED_MASTER_LIST), BUNDLED_MASTER_LIST_SHA256);
        let store = CscaStore::bundled();
        assert!(store.len() > 500, "{}", store.len());
        let japan = store.anchors.iter().filter(|anchor| {
            Certificate::from_der(&anchor.der).is_ok_and(|c| c.tbs_certificate.subject.to_string().contains("C=JP"))
        });
        assert!(japan.count() > 0);
    }

    #[test]
    fn a_dsc_issued_by_a_listed_csca_is_anchored() {
        let store = CscaStore::from_master_list(&fixture("master-list.ml")).unwrap();
        assert_eq!(store.len(), 1);
        assert!(store.anchors(&fixture("dsc.der"), NOW));
    }

    #[test]
    fn a_self_signed_dsc_is_not_anchored() {
        let store = CscaStore::from_master_list(&fixture("master-list.ml")).unwrap();
        assert!(!store.anchors(&fixture("dsc-self.der"), NOW));
        // Not even when it is itself in the store.
        assert!(!CscaStore::from_certificates([fixture("dsc-self.der").as_slice()]).anchors(&fixture("dsc-self.der"), NOW));
    }

    #[test]
    fn a_csca_of_the_same_name_with_another_key_does_not_anchor() {
        let store = CscaStore::from_certificates([fixture("csca-other.der").as_slice()]);
        assert_eq!(store.len(), 1);
        assert!(!store.anchors(&fixture("dsc.der"), NOW));
        assert!(!CscaStore::default().anchors(&fixture("dsc.der"), NOW));
    }

    #[test]
    fn what_is_not_a_master_list_is_an_error() {
        assert!(CscaStore::from_master_list(&fixture("sod.der")).is_err());
        assert!(CscaStore::from_master_list(b"\x30\x84\xff\xff\xff\xff").is_err());
        assert!(CscaStore::from_master_list(&[]).is_err());
    }
}
