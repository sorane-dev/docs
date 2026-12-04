// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use ibis_pdf::cos::{CosDict, CosObj, ObjectId, StreamData};
use ibis_pdf::signature::{
    CertificateTrust, CmsInspection, CmsSigner, CmsSignerStatus, RevocationStatus,
    SignatureInspection, TimestampStatus, inspect_signature_evidence, trust_anchor_der,
};
use ibis_pdf::{PdfContainer, SaveMode};

const PDF: &[u8] = include_bytes!("fixtures/evidence/archive.pdf");
const ROOT: &[u8] = include_bytes!("fixtures/evidence/root.pem");
const REVOKED_CRL: &[u8] = include_bytes!("fixtures/evidence/revoked.crl.der");

fn inspect(bytes: Vec<u8>, anchors: &[Vec<u8>], time: Option<u64>) -> SignatureInspection {
    let mut pdf = PdfContainer::from_bytes(bytes).unwrap();
    inspect_signature_evidence(&mut pdf, anchors, time).unwrap()
}

fn signer(report: &SignatureInspection) -> &CmsSigner {
    let CmsInspection::Signers(signers) = &report.signatures[0].cms else {
        panic!("missing signature observations");
    };
    &signers[0]
}

fn archive_time() -> u64 {
    inspect(PDF.to_vec(), &[], None).signatures[1]
        .document_timestamp
        .as_ref()
        .unwrap()
        .certificate
        .reference_unix_seconds
        .expect("independent RFC 3161 timestamp")
}

#[test]
fn validates_rfc3161_and_dss_with_an_explicit_root() {
    let reference = archive_time() + 30;
    let report = inspect(
        PDF.to_vec(),
        &[trust_anchor_der(ROOT).unwrap()],
        Some(reference),
    );
    assert!(report.dss.present && !report.dss.unreadable);
    assert_eq!(
        (
            report.dss.certificates,
            report.dss.crls,
            report.dss.ocsp_responses
        ),
        (1, 1, 1)
    );
    assert_eq!(signer(&report).status, CmsSignerStatus::MatchesEmbeddedKey);
    assert_eq!(signer(&report).evidence.trust, CertificateTrust::Trusted);
    assert_eq!(signer(&report).evidence.revocation, RevocationStatus::Good);
    let timestamp = signer(&report).timestamp.as_ref().unwrap();
    assert_eq!(timestamp.status, TimestampStatus::Matches);
    assert_eq!(
        signer(&report).evidence.reference_unix_seconds,
        timestamp.trusted_time()
    );
    assert!(timestamp.trusted_time().unwrap() < reference);
    assert_eq!(
        report.signatures[1]
            .document_timestamp
            .as_ref()
            .unwrap()
            .trusted_time(),
        Some(archive_time())
    );
    assert_eq!(report.dss_timestamp, Some(1));
}

#[test]
fn historical_validation_survives_signer_expiry() {
    let far_future = archive_time() + 11 * 365 * 24 * 3600;
    let report = inspect(
        PDF.to_vec(),
        &[trust_anchor_der(ROOT).unwrap()],
        Some(far_future),
    );
    let signer = signer(&report);
    assert_eq!(signer.evidence.trust, CertificateTrust::Trusted);
    assert_eq!(signer.evidence.revocation, RevocationStatus::Good);
    assert_eq!(
        signer.evidence.reference_unix_seconds,
        signer.timestamp.as_ref().unwrap().trusted_time()
    );
    assert!(signer.evidence.reference_unix_seconds.unwrap() < far_future);
}

#[test]
fn embedded_dss_root_is_not_a_trust_anchor() {
    let report = inspect(PDF.to_vec(), &[], Some(archive_time() + 30));
    assert_eq!(signer(&report).evidence.trust, CertificateTrust::NotChecked);
    let timestamp = signer(&report).timestamp.as_ref().unwrap();
    assert_eq!(timestamp.status, TimestampStatus::Matches);
    assert_eq!(timestamp.trusted_time(), None);
    assert_eq!(report.dss_timestamp, None);
}

#[test]
fn accepts_ocsp_without_a_crl_and_reports_the_uncovered_dss_revision() {
    let mut document = PdfContainer::from_bytes(PDF.to_vec()).unwrap();
    let id = ObjectId::new(8, 0);
    let mut dss = document.resolve(id).unwrap().as_dict().unwrap().clone();
    dss.remove(b"CRLs");
    document.set_object(id, CosObj::Dict(dss));
    let bytes = document.save(SaveMode::Incremental).unwrap();
    let report = inspect(
        bytes,
        &[trust_anchor_der(ROOT).unwrap()],
        Some(archive_time() + 30),
    );
    assert_eq!(report.dss.crls, 0);
    assert_eq!(signer(&report).evidence.revocation, RevocationStatus::Good);
    assert_eq!(report.dss_timestamp, None);
}

#[test]
fn validates_a_directly_delegated_ocsp_responder() {
    let ocsp = include_bytes!("fixtures/evidence/delegated.ocsp.der");
    let mut document = PdfContainer::from_bytes(PDF.to_vec()).unwrap();
    let id = ObjectId::new(8, 0);
    let mut dss = document.resolve(id).unwrap().as_dict().unwrap().clone();
    dss.remove(b"CRLs");
    document.set_object(id, CosObj::Dict(dss));
    let mut dict = CosDict::default();
    dict.set(b"Length".to_vec(), CosObj::Int(ocsp.len() as i64));
    document.set_object(
        ObjectId::new(11, 0),
        CosObj::Stream {
            dict,
            data: StreamData::Owned {
                bytes: ocsp.to_vec(),
                encoded: false,
            },
        },
    );
    let report = inspect(
        document.save(SaveMode::Incremental).unwrap(),
        &[trust_anchor_der(ROOT).unwrap()],
        Some(archive_time() + 30),
    );
    assert_eq!(report.dss.crls, 0);
    assert_eq!(signer(&report).evidence.revocation, RevocationStatus::Good);
    assert!(
        signer(&report)
            .timestamp
            .as_ref()
            .unwrap()
            .trusted_time()
            .is_some()
    );
}

#[test]
fn uses_the_covered_document_timestamp_when_the_signer_has_no_own_timestamp() {
    let pdf = include_bytes!("fixtures/evidence/archive-only.pdf");
    let report = inspect(
        pdf.to_vec(),
        &[trust_anchor_der(ROOT).unwrap()],
        Some(archive_time() + 60),
    );
    assert!(signer(&report).timestamp.is_none());
    let document_time = report.signatures[1]
        .document_timestamp
        .as_ref()
        .unwrap()
        .trusted_time();
    assert!(document_time.is_some());
    assert_eq!(
        signer(&report).evidence.reference_unix_seconds,
        document_time
    );
}

#[test]
fn reports_current_revocation_without_fresh_timestamp_evidence() {
    let mut document = PdfContainer::from_bytes(PDF.to_vec()).unwrap();
    let id = ObjectId::new(8, 0);
    let mut dss = document.resolve(id).unwrap().as_dict().unwrap().clone();
    dss.remove(b"OCSPs");
    document.set_object(id, CosObj::Dict(dss));
    let mut stream_dict = CosDict::default();
    stream_dict.set(b"Length".to_vec(), CosObj::Int(REVOKED_CRL.len() as i64));
    document.set_object(
        ObjectId::new(10, 0),
        CosObj::Stream {
            dict: stream_dict,
            data: StreamData::Owned {
                bytes: REVOKED_CRL.to_vec(),
                encoded: false,
            },
        },
    );
    let bytes = document.save(SaveMode::Incremental).unwrap();
    let mut reopened = PdfContainer::from_bytes(bytes.clone()).unwrap();
    let CosObj::Stream { dict, data } = reopened.resolve(ObjectId::new(10, 0)).unwrap() else {
        panic!("CRL stream missing");
    };
    assert_eq!(reopened.decode_stream(&dict, &data).unwrap(), REVOKED_CRL);
    // The new CRL was issued after the original stamp. Assess the signer now
    // using evidence of current certificate status.
    let report = inspect(
        bytes,
        &[trust_anchor_der(ROOT).unwrap()],
        Some(archive_time() + 30),
    );
    assert_eq!(signer(&report).evidence.trust, CertificateTrust::Trusted);
    assert_eq!(report.dss.crls, 1, "{report:?}");
    assert_eq!(report.dss.ocsp_responses, 0);
    assert_eq!(
        signer(&report).evidence.revocation,
        RevocationStatus::Revoked,
        "timestamp: {:?}; evidence: {:?}",
        signer(&report).timestamp,
        signer(&report).evidence
    );
    assert_eq!(report.dss_timestamp, None);
}

#[test]
fn reports_a_modified_archive_timestamp_imprint() {
    let mut changed = PDF.to_vec();
    let position = changed
        .windows(b"/Certs [9 0 R]".len())
        .position(|bytes| bytes == b"/Certs [9 0 R]")
        .unwrap();
    // Whitespace is equivalent in the PDF object but changes the stamped bytes.
    changed[position + 6] = b'\t';
    let report = inspect(
        changed,
        &[trust_anchor_der(ROOT).unwrap()],
        Some(archive_time() + 30),
    );
    assert_eq!(signer(&report).status, CmsSignerStatus::MatchesEmbeddedKey);
    assert_eq!(
        report.signatures[1]
            .document_timestamp
            .as_ref()
            .unwrap()
            .status,
        TimestampStatus::ImprintMismatch
    );
    assert_eq!(report.dss_timestamp, None);
}
