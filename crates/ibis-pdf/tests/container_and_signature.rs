// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork (contributed under the ibisOffice CLA, https://github.com/ibisjp/ibis-office/issues/235)
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use ibis_pdf::cos::{CosDict, CosObj, ObjectId, StreamData};
use ibis_pdf::scene::collect_pages;
use ibis_pdf::signature::{
    ByteRangeStatus, CmsInspection, CmsSignerStatus, SubFilter, compute_byte_range_sha256,
    inspect_signatures,
};
use ibis_pdf::{PdfContainer, SaveMode};
use sha2::{Digest, Sha256};

fn build_synthetic_pdf(page_count: usize, content_text: &str) -> Vec<u8> {
    use std::io::Write as _;
    let mut out = Vec::new();
    out.extend_from_slice(b"%PDF-1.7\n");

    let mut offsets: Vec<(u32, usize)> = Vec::new();

    // 1: Catalog
    offsets.push((1, out.len()));
    out.extend_from_slice(b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n");

    // 2: Pages (MediaBox inherited by kids)
    offsets.push((2, out.len()));
    let kids: Vec<String> = (0..page_count)
        .map(|i| format!("{} 0 R", 3 + i * 2))
        .collect();
    let _ = writeln!(
        out,
        "2 0 obj\n<< /Type /Pages /Count {page_count} /Kids [{}] /MediaBox [0 0 595 842] >>\nendobj",
        kids.join(" ")
    );

    let compressed = miniz_oxide::deflate::compress_to_vec_zlib(content_text.as_bytes(), 6);
    for i in 0..page_count {
        let page_num = 3 + i * 2;
        let stm_num = page_num + 1;
        offsets.push((page_num as u32, out.len()));
        let _ = writeln!(
            out,
            "{page_num} 0 obj\n<< /Type /Page /Parent 2 0 R /Contents {stm_num} 0 R >>\nendobj"
        );
        offsets.push((stm_num as u32, out.len()));
        let _ = writeln!(
            out,
            "{stm_num} 0 obj\n<< /Filter /FlateDecode /Length {} >>\nstream",
            compressed.len()
        );
        out.extend_from_slice(&compressed);
        out.extend_from_slice(b"\nendstream\nendobj\n");
    }

    let size = 3 + page_count * 2;
    let xref_offset = out.len();
    let _ = writeln!(out, "xref\n0 {size}");
    out.extend_from_slice(b"0000000000 65535 f \n");
    for &(_, off) in &offsets {
        let _ = writeln!(out, "{off:010} 00000 n ");
    }
    let _ = writeln!(
        out,
        "trailer\n<< /Size {size} /Root 1 0 R >>\nstartxref\n{xref_offset}\n%%EOF"
    );
    out
}

fn build_signed_pdf() -> (Vec<u8>, [u8; 32]) {
    use std::io::Write as _;
    let mut out = Vec::new();
    out.extend_from_slice(b"%PDF-1.7\n");

    let mut offsets = Vec::new();
    offsets.push((1, out.len()));
    out.extend_from_slice(
        b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [4 0 R] >> >>\nendobj\n",
    );
    offsets.push((2, out.len()));
    out.extend_from_slice(
        b"2 0 obj\n<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 595 842] >>\nendobj\n",
    );
    offsets.push((3, out.len()));
    out.extend_from_slice(b"3 0 obj\n<< /Type /Page /Parent 2 0 R >>\nendobj\n");
    offsets.push((4, out.len()));
    out.extend_from_slice(b"4 0 obj\n<< /FT /Sig /T (Signature1) /V 5 0 R >>\nendobj\n");

    offsets.push((5, out.len()));
    // Fixed-width placeholder for ByteRange and Contents so we can patch offsets cleanly.
    let br_placeholder = b"[0000000000 0000000000 0000000000 0000000000]";
    let contents_hex = format!("<{}>", "AA".repeat(32));
    let _ = write!(
        out,
        "5 0 obj\n<< /Type /Sig /SubFilter /adbe.pkcs7.detached /Name (Masaharu) /Reason (Approval) /ByteRange "
    );
    let br_pos = out.len();
    out.extend_from_slice(br_placeholder);
    out.extend_from_slice(b" /Contents ");
    let contents_start = out.len();
    out.extend_from_slice(contents_hex.as_bytes());
    let contents_end = out.len();
    out.extend_from_slice(b" >>\nendobj\n");

    let xref_offset = out.len();
    out.extend_from_slice(b"xref\n0 6\n0000000000 65535 f \n");
    for off in offsets {
        let _ = writeln!(out, "{:010} 00000 n ", off.1);
    }
    let _ = writeln!(
        out,
        "trailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n{xref_offset}\n%%EOF"
    );

    let br = [
        0usize,
        contents_start,
        contents_end,
        out.len() - contents_end,
    ];
    let br_formatted = format!("[{:010} {:010} {:010} {:010}]", br[0], br[1], br[2], br[3]);
    assert_eq!(br_formatted.len(), br_placeholder.len());
    out[br_pos..br_pos + br_placeholder.len()].copy_from_slice(br_formatted.as_bytes());

    let mut hasher = Sha256::new();
    hasher.update(&out[br[0]..br[0] + br[1]]);
    hasher.update(&out[br[2]..br[2] + br[3]]);
    let digest: [u8; 32] = hasher.finalize().into();
    (out, digest)
}

#[test]
fn parses_pages_and_decodes_flate_stream() {
    let pdf = build_synthetic_pdf(2, "BT /F1 12 Tf 72 720 Td (Hello) Tj ET");
    let mut container = PdfContainer::from_bytes(pdf).expect("valid PDF");
    assert_eq!(container.revisions().len(), 1);

    let pages = collect_pages(&mut container).expect("pages");
    assert_eq!(pages.len(), 2);
    assert_eq!(pages[0].media_box.width(), 595.0);
    assert_eq!(pages[1].media_box.height(), 842.0);

    let page0 = container.resolve(pages[0].object_id).expect("page 0");
    let stm_id = page0.as_dict().unwrap().get_ref(b"Contents").unwrap();
    let CosObj::Stream { dict, data } = container.resolve(stm_id).unwrap() else {
        panic!("expected stream");
    };
    let decoded = container.decode_stream(&dict, &data).unwrap();
    assert_eq!(decoded, b"BT /F1 12 Tf 72 720 Td (Hello) Tj ET");
}

#[test]
fn incremental_update_preserves_original_bytes_and_revisions() {
    let original = build_synthetic_pdf(1, "BT ET");
    let mut container = PdfContainer::from_bytes(original.clone()).unwrap();

    // Add a new annotation-like dictionary object and attach it to Page 1.
    let mut annot = CosDict::new();
    annot.set(b"Type".to_vec(), CosObj::Name(b"Annot".to_vec()));
    annot.set(b"Subtype".to_vec(), CosObj::Name(b"Text".to_vec()));
    let annot_id = container.alloc_object(CosObj::Dict(annot));

    let page_id = ObjectId::new(3, 0);
    let mut page_dict = container
        .resolve(page_id)
        .unwrap()
        .as_dict()
        .unwrap()
        .clone();
    page_dict.set(
        b"Annots".to_vec(),
        CosObj::Array(vec![CosObj::Ref(annot_id)]),
    );
    container.set_object(page_id, CosObj::Dict(page_dict));

    let updated = container.save(SaveMode::Incremental).unwrap();
    assert!(
        updated.starts_with(&original),
        "incremental update must not alter original bytes"
    );

    let mut reloaded = PdfContainer::from_bytes(updated).unwrap();
    assert_eq!(reloaded.revisions().len(), 2);

    // Revision 0 has no /Annots; Revision 1 has /Annots.
    let rev0_page = reloaded.resolve_at(page_id, 0).unwrap();
    assert!(rev0_page.as_dict().unwrap().get(b"Annots").is_none());

    let rev1_page = reloaded.resolve_at(page_id, 1).unwrap();
    let annots = rev1_page.as_dict().unwrap().get_array(b"Annots").unwrap();
    assert_eq!(annots, &[CosObj::Ref(annot_id)]);
    assert_eq!(reloaded.changed_objects_after(0), vec![3, annot_id.num]);
}

#[test]
fn signature_byte_range_survives_incremental_update() {
    let (signed_pdf, expected_digest) = build_signed_pdf();
    let mut container = PdfContainer::from_bytes(signed_pdf).unwrap();

    let sigs = inspect_signatures(&mut container).unwrap();
    assert_eq!(sigs.len(), 1);
    assert_eq!(sigs[0].field_name, "Signature1");
    assert_eq!(sigs[0].signer_name.as_deref(), Some("Masaharu"));
    assert_eq!(sigs[0].sub_filter, Some(SubFilter::AdbePkcs7Detached));
    assert_eq!(sigs[0].status, ByteRangeStatus::CoversWholeFile);
    assert_eq!(
        compute_byte_range_sha256(&container, &sigs[0]).unwrap(),
        expected_digest
    );

    // Append a new object in an incremental update.
    let note_id = container.alloc_object(CosObj::Stream {
        dict: CosDict::new(),
        data: StreamData::Owned {
            bytes: b"post-sign note".to_vec(),
            encoded: false,
        },
    });
    let updated_pdf = container.save(SaveMode::Incremental).unwrap();

    let mut reloaded = PdfContainer::from_bytes(updated_pdf).unwrap();
    let sigs_after = inspect_signatures(&mut reloaded).unwrap();
    assert_eq!(sigs_after.len(), 1);
    assert_eq!(
        sigs_after[0].status,
        ByteRangeStatus::CoversRevisionWithSubsequentUpdates {
            revision: 0,
            changed_objects: vec![note_id.num],
        }
    );
    // The signed byte range digest itself must remain completely intact.
    assert_eq!(
        compute_byte_range_sha256(&reloaded, &sigs_after[0]).unwrap(),
        expected_digest
    );
}

const RSA_SIGNED_PDF: &[u8] = include_bytes!("fixtures/signatures/rsa-sha256.pdf");
const ECDSA_SIGNED_PDF: &[u8] = include_bytes!("fixtures/signatures/ecdsa-p384-sha384.pdf");
const ML_DSA_SIGNED_PDF: &[u8] = include_bytes!("fixtures/signatures/ml-dsa-87-sha512.pdf");

fn inspect_one(pdf: &[u8]) -> ibis_pdf::SignatureRecord {
    let mut container = PdfContainer::from_bytes(pdf.to_vec()).unwrap();
    let mut signatures = inspect_signatures(&mut container).unwrap();
    assert_eq!(signatures.len(), 1);
    signatures.pop().unwrap()
}

#[test]
fn checks_openssl_detached_signatures_and_detects_changed_content() {
    for (pdf, algorithm) in [
        (RSA_SIGNED_PDF, "1.2.840.113549.1.1.1"),
        (ECDSA_SIGNED_PDF, "1.2.840.10045.4.3.3"),
        (ML_DSA_SIGNED_PDF, "2.16.840.1.101.3.4.3.19"),
    ] {
        let record = inspect_one(pdf);
        assert_eq!(record.status, ByteRangeStatus::CoversWholeFile);
        let CmsInspection::Signers(signers) = record.cms else {
            panic!("expected CMS result, got {:?}", record.cms);
        };
        assert_eq!(signers.len(), 1);
        assert_eq!(signers[0].signature_oid, algorithm);
        assert_eq!(signers[0].status, CmsSignerStatus::MatchesEmbeddedKey);

        let mut changed = pdf.to_vec();
        let position = changed.windows(3).position(|part| part == b"300").unwrap();
        changed[position] = b'4';
        let CmsInspection::Signers(signers) = inspect_one(&changed).cms else {
            panic!("expected CMS result for changed content");
        };
        assert_eq!(signers[0].status, CmsSignerStatus::ContentDigestMismatch);
    }
}

#[test]
fn verifies_original_revision_after_incremental_append() {
    let mut container = PdfContainer::from_bytes(ML_DSA_SIGNED_PDF.to_vec()).unwrap();
    let added = container.alloc_object(CosObj::Int(42));
    let record = inspect_one(&container.save(SaveMode::Incremental).unwrap());
    assert_eq!(
        record.status,
        ByteRangeStatus::CoversRevisionWithSubsequentUpdates {
            revision: 0,
            changed_objects: vec![added.num],
        }
    );
    let CmsInspection::Signers(signers) = record.cms else {
        panic!("expected CMS result");
    };
    assert_eq!(signers[0].status, CmsSignerStatus::MatchesEmbeddedKey);
}

#[test]
fn rejects_byte_range_that_excludes_anything_beyond_contents() {
    let record = inspect_one(RSA_SIGNED_PDF);
    let mut changed = RSA_SIGNED_PDF.to_vec();
    let offset = changed
        .windows(b"/ByteRange [".len())
        .position(|part| part == b"/ByteRange [")
        .unwrap()
        + b"/ByteRange [0000000000 ".len();
    changed[offset..offset + 10]
        .copy_from_slice(format!("{:010}", record.byte_range[1] - 1).as_bytes());
    assert_eq!(inspect_one(&changed).cms, CmsInspection::InvalidByteRange);

    let mut appended = RSA_SIGNED_PDF.to_vec();
    appended.extend_from_slice(
        b"
% trailing bytes outside the signed revision
",
    );
    assert_eq!(inspect_one(&appended).cms, CmsInspection::InvalidByteRange);
}

#[test]
fn rejects_nonzero_cms_padding() {
    let record = inspect_one(RSA_SIGNED_PDF);
    let mut changed = RSA_SIGNED_PDF.to_vec();
    changed[record.byte_range[2] - 2] = b'1';
    assert_eq!(inspect_one(&changed).cms, CmsInspection::Malformed);
}

#[test]
fn rejects_wrong_signature_value_with_matching_content_digest() {
    use cms::content_info::ContentInfo;
    use cms::signed_data::SignedData;
    use der::{Decode, SliceReader};
    use std::fmt::Write as _;

    let record = inspect_one(RSA_SIGNED_PDF);
    let content = ContentInfo::decode(&mut SliceReader::new(&record.cms_bytes).unwrap()).unwrap();
    let cms: SignedData = content.content.decode_as().unwrap();
    let sig = cms.signer_infos.0.get(0).unwrap().signature.as_bytes();
    let mut hex = String::new();
    for byte in sig {
        write!(hex, "{byte:02X}").unwrap();
    }

    let mut changed = RSA_SIGNED_PDF.to_vec();
    let position = changed
        .windows(hex.len())
        .position(|part| part == hex.as_bytes())
        .unwrap();
    let last = position + hex.len() - 1;
    changed[last] = if changed[last] == b'0' { b'1' } else { b'0' };
    let CmsInspection::Signers(signers) = inspect_one(&changed).cms else {
        panic!("expected CMS result");
    };
    assert_eq!(signers[0].status, CmsSignerStatus::SignatureMismatch);
}

#[test]
fn approval_signing_keeps_the_original_and_covers_the_new_revision() {
    use ibis_pdf::signing::{create_rsa_sha256, sign_detached, verify_approval_copy};
    use rsa::pkcs1v15::Pkcs1v15Sign;
    use rsa::pkcs8::DecodePrivateKey;

    let original = build_synthetic_pdf(1, "q Q");
    let name = "Synthetic Test Signer";
    let date = "D:20261204070000Z";
    let key = rsa::RsaPrivateKey::from_pkcs8_der(include_bytes!(
        "fixtures/signatures/synthetic-signing-key.der"
    ))
    .unwrap();
    let cert = include_bytes!("fixtures/signatures/synthetic-signing-cert.der");
    let sign = |digest| create_rsa_sha256(digest, cert, None, |digest| {
        Ok(key.sign(Pkcs1v15Sign::new::<Sha256>(), &digest).unwrap())
    });
    let signed = sign_detached(original.clone(), name, date, sign).unwrap();
    assert!(signed.starts_with(&original));
    verify_approval_copy(&original, &signed).unwrap();

    // A signed incremental revision can retain the original prefix while
    // changing its contents. The handoff only accepts the approval update.
    let mut changed = PdfContainer::from_bytes(original.clone()).unwrap();
    changed.alloc_object(CosObj::Int(42));
    let changed = changed.save(SaveMode::Incremental).unwrap();
    let substituted = sign_detached(changed, name, date, sign).unwrap();
    assert!(substituted.starts_with(&original));
    assert!(verify_approval_copy(&original, &substituted).is_err());
    assert!(verify_approval_copy(&original, &original).is_err());
    let mut document = PdfContainer::from_bytes(signed.clone()).unwrap();
    let signatures = inspect_signatures(&mut document).unwrap();
    assert_eq!(signatures.len(), 1);
    let record = &signatures[0];
    assert_eq!(record.status, ByteRangeStatus::CoversWholeFile);
    assert_eq!(record.signer_name.as_deref(), Some(name));
    assert_eq!(record.sub_filter, Some(SubFilter::AdbePkcs7Detached));
    assert!(matches!(&record.cms, CmsInspection::Signers(signers)
        if signers.len() == 1 && signers[0].status == CmsSignerStatus::MatchesEmbeddedKey));

    // Pre-existing signed files are refused before invoking the signing provider.
    assert!(sign_detached(signed, name, date, |_| panic!("already signed")).is_err());
    assert!(sign_detached(original, name, date, |_| Ok(vec![1, 2, 3])).is_err());
}

#[test]
fn approval_signing_with_ranges_delegates_digest_computation() {
    use ibis_pdf::signing::{create_rsa_sha256, sign_detached_with_ranges};
    use rsa::pkcs1v15::Pkcs1v15Sign;
    use rsa::pkcs8::DecodePrivateKey;

    let original = build_synthetic_pdf(1, "q Q");
    let key = rsa::RsaPrivateKey::from_pkcs8_der(include_bytes!(
        "fixtures/signatures/synthetic-signing-key.der"
    ))
    .unwrap();
    let cert = include_bytes!("fixtures/signatures/synthetic-signing-cert.der");
    let signed = sign_detached_with_ranges(original, "Range Signer", "D:20261204070000Z", |ranges| {
        let mut hasher = Sha256::new();
        for part in ranges {
            hasher.update(part);
        }
        let digest: [u8; 32] = hasher.finalize().into();
        create_rsa_sha256(digest, cert, None, |d| {
            Ok(key.sign(Pkcs1v15Sign::new::<Sha256>(), &d).unwrap())
        })
    })
    .unwrap();

    let mut document = PdfContainer::from_bytes(signed).unwrap();
    let signatures = inspect_signatures(&mut document).unwrap();
    assert_eq!(signatures.len(), 1);
    assert_eq!(signatures[0].status, ByteRangeStatus::CoversWholeFile);
    assert!(matches!(&signatures[0].cms, CmsInspection::Signers(signers)
        if signers.len() == 1 && signers[0].status == CmsSignerStatus::MatchesEmbeddedKey));
}

#[test]
fn ml_dsa_87_pdf_signing_and_inspection_roundtrips() {
    use der::asn1::{BitString, GeneralizedTime, Uint};
    use der::{Decode, Encode};
    use ibis_pdf::signing::{create_mldsa87_cms, sign_detached_with_ranges};
    use ml_dsa::signature::Signer as _;
    use ml_dsa::{Keypair, MlDsa87, Seed, SigningKey};
    use sha2::Sha512;
    use x509_cert::Certificate;
    use x509_cert::name::Name;
    use x509_cert::serial_number::SerialNumber;
    use x509_cert::spki::{AlgorithmIdentifierOwned, ObjectIdentifier, SubjectPublicKeyInfoOwned};
    use x509_cert::time::{Time, Validity};

    let seed = Seed::from([42u8; 32]);
    let sk = SigningKey::<MlDsa87>::from_seed(&seed);
    let pk_bytes = sk.verifying_key().encode();

    let ml_dsa_87_oid = ObjectIdentifier::new_unwrap("2.16.840.1.101.3.4.3.19");
    let alg = AlgorithmIdentifierOwned {
        oid: ml_dsa_87_oid,
        parameters: None,
    };
    let dn = Name::from_der(
        &x509_cert::Certificate::from_der(include_bytes!(
            "fixtures/signatures/synthetic-signing-cert.der"
        ))
        .unwrap()
        .tbs_certificate
        .subject
        .to_der()
        .unwrap(),
    )
    .unwrap();
    let tbs = x509_cert::certificate::TbsCertificate {
        version: x509_cert::certificate::Version::V3,
        serial_number: SerialNumber::new(&[1]).unwrap(),
        signature: alg.clone(),
        issuer: dn.clone(),
        validity: Validity {
            not_before: Time::GeneralTime(GeneralizedTime::from_date_time(
                der::DateTime::new(2026, 1, 1, 0, 0, 0).unwrap(),
            )),
            not_after: Time::GeneralTime(GeneralizedTime::from_date_time(
                der::DateTime::new(2030, 1, 1, 0, 0, 0).unwrap(),
            )),
        },
        subject: dn,
        subject_public_key_info: SubjectPublicKeyInfoOwned {
            algorithm: alg.clone(),
            subject_public_key: BitString::from_bytes(&pk_bytes).unwrap(),
        },
        issuer_unique_id: None,
        subject_unique_id: None,
        extensions: None,
    };
    let tbs_der = tbs.to_der().unwrap();
    let cert_sig = sk.sign(&tbs_der).encode();
    let cert = Certificate {
        tbs_certificate: tbs,
        signature_algorithm: alg,
        signature: BitString::from_bytes(&cert_sig).unwrap(),
    };
    let cert_der = cert.to_der().unwrap();

    let original = build_synthetic_pdf(1, "q Q");
    let signed =
        sign_detached_with_ranges(original, "ML-DSA-87 Test Signer", "D:20261204070000Z", |ranges| {
            let mut hasher = Sha512::new();
            for part in ranges {
                hasher.update(part);
            }
            let digest: [u8; 64] = hasher.finalize().into();
            create_mldsa87_cms(digest, &cert_der, None, |attrs_der| {
                Ok(sk.sign(attrs_der).encode().to_vec())
            })
        })
        .unwrap();

    let mut document = PdfContainer::from_bytes(signed).unwrap();
    let signatures = inspect_signatures(&mut document).unwrap();
    assert_eq!(signatures.len(), 1);
    let record = &signatures[0];
    assert_eq!(record.status, ByteRangeStatus::CoversWholeFile);
    assert!(matches!(&record.cms, CmsInspection::Signers(signers)
        if signers.len() == 1
            && signers[0].status == CmsSignerStatus::MatchesEmbeddedKey
            && signers[0].signature_name == Some("ML-DSA-87")
            && signers[0].digest_name == Some("SHA-512")));
    let _ = Uint::new(&[1]);
}

#[test]
fn signature_material_preserves_dss_vri_and_attachment_origins() {
    use ibis_pdf::cos::CosString;
    use ibis_pdf::signature_artifacts::{read_dss_documents, read_trust_list_attachments};

    let mut pdf = PdfContainer::from_bytes(build_synthetic_pdf(1, "")).unwrap();
    let (catalog_id, mut catalog) = pdf.catalog().unwrap();
    let crl = b"synthetic CRL stream";
    let mut compressed = CosDict::new();
    compressed.set(b"Filter", CosObj::Name(b"FlateDecode".to_vec()));
    let crl_ref = pdf.alloc_object(CosObj::Stream {
        dict: compressed,
        data: StreamData::Owned {
            bytes: miniz_oxide::deflate::compress_to_vec_zlib(crl, 6),
            encoded: true,
        },
    });
    let mut vri_info = CosDict::new();
    vri_info.set(b"CRL", CosObj::Array(vec![CosObj::Ref(crl_ref)]));
    let mut vri = CosDict::new();
    vri.set(b"000ABC", CosObj::Dict(vri_info));
    let mut dss = CosDict::new();
    dss.set(b"VRI", CosObj::Dict(vri));
    catalog.set(b"DSS", CosObj::Dict(dss));

    let trust_xml = b"<SecuritySettings><TrustedIdentities/></SecuritySettings>";
    let mut embedded = CosDict::new();
    embedded.set(b"Subtype", CosObj::Name(b"text/xml".to_vec()));
    let xml_ref = pdf.alloc_object(CosObj::Stream {
        dict: embedded,
        data: StreamData::Owned { bytes: trust_xml.to_vec(), encoded: false },
    });
    let mut files = CosDict::new();
    files.set(b"F", CosObj::Ref(xml_ref));
    let mut spec = CosDict::new();
    spec.set(b"F", CosObj::Str(CosString::Literal(b"trust-list.xml".to_vec())));
    spec.set(b"EF", CosObj::Dict(files));
    let mut tree = CosDict::new();
    tree.set(b"Names", CosObj::Array(vec![
        CosObj::Str(CosString::Literal(b"trust-list.xml".to_vec())),
        CosObj::Dict(spec),
    ]));
    let mut names = CosDict::new();
    names.set(b"EmbeddedFiles", CosObj::Dict(tree));
    catalog.set(b"Names", CosObj::Dict(names));
    pdf.set_object(catalog_id, CosObj::Dict(catalog));

    let dss = read_dss_documents(&mut pdf);
    assert!(!dss.incomplete);
    assert_eq!(dss.documents[0].source, "PDF /DSS /VRI /000ABC /CRL[0]");
    assert_eq!(dss.documents[0].bytes, crl);
    let attachments = read_trust_list_attachments(&mut pdf);
    assert!(!attachments.incomplete);
    assert_eq!(attachments.documents[0].extension, "xml");
    assert_eq!(attachments.documents[0].bytes, trust_xml);
}


#[test]
fn detached_signature_can_be_verified_against_the_exact_zip_bytes() {
    use ibis_pdf::signing::{check_detached_cms, create_rsa_sha256};
    use rsa::{RsaPrivateKey, pkcs1v15::Pkcs1v15Sign, pkcs8::DecodePrivateKey};

    let key = RsaPrivateKey::from_pkcs8_der(include_bytes!(
        "fixtures/signatures/synthetic-signing-key.der"
    )).unwrap();
    let certificate = include_bytes!("fixtures/signatures/synthetic-signing-cert.der");
    // Empty ZIP with no entries and no archive comment.
    let mut zip = [0; 22];
    zip[..4].copy_from_slice(b"PK\x05\x06");
    let cms = create_rsa_sha256(Sha256::digest(zip).into(), certificate, None, |digest| {
        Ok(key.sign(Pkcs1v15Sign::new::<Sha256>(), &digest).unwrap())
    }).unwrap();
    check_detached_cms(&cms, [&zip, &[]]).unwrap();
    zip[0] ^= 1;
    assert!(check_detached_cms(&cms, [&zip, &[]]).is_err());
}

#[test]
fn cosigning_dss_and_document_timestamp_preserve_prior_signatures() {
    use ibis_pdf::signing::{
        append_dss_incremental, check_cosigning_input, cosign_detached, create_rsa_sha256,
        prepare_document_timestamp, sign_detached,
    };
    use rsa::pkcs1v15::Pkcs1v15Sign;
    use rsa::pkcs8::DecodePrivateKey;

    let original = build_synthetic_pdf(1, "q Q");
    let key = rsa::RsaPrivateKey::from_pkcs8_der(include_bytes!(
        "fixtures/signatures/synthetic-signing-key.der"
    ))
    .unwrap();
    let cert = include_bytes!("fixtures/signatures/synthetic-signing-cert.der");
    let sign = |digest| {
        create_rsa_sha256(digest, cert, None, |digest| {
            Ok(key.sign(Pkcs1v15Sign::new::<Sha256>(), &digest).unwrap())
        })
    };

    // 1. First signature
    let signed_once = sign_detached(original, "First Signer", "D:20261211010000Z", sign).unwrap();
    check_cosigning_input(&signed_once).unwrap();

    // 2. Co-signature (second incremental approval signature)
    let signed_twice = cosign_detached(
        signed_once.clone(),
        "Second Co-Signer",
        "D:20261211020000Z",
        sign,
    )
    .unwrap();
    assert!(signed_twice.starts_with(&signed_once));

    let mut doc2 = PdfContainer::from_bytes(signed_twice.clone()).unwrap();
    let sigs2 = inspect_signatures(&mut doc2).unwrap();
    assert_eq!(sigs2.len(), 2);
    assert_eq!(sigs2[0].signer_name.as_deref(), Some("First Signer"));
    assert_eq!(sigs2[1].signer_name.as_deref(), Some("Second Co-Signer"));
    assert_eq!(sigs2[1].status, ByteRangeStatus::CoversWholeFile);
    for rec in &sigs2 {
        assert!(matches!(
            &rec.cms,
            CmsInspection::Signers(signers)
                if signers.len() == 1 && signers[0].status == CmsSignerStatus::MatchesEmbeddedKey
        ));
    }

    // 3. Append /DSS (PAdES-LTV validation artifacts)
    let with_dss = append_dss_incremental(
        signed_twice.clone(),
        &[cert.as_slice()],
        &[b"synthetic-crl"],
        &[],
    )
    .unwrap();
    assert!(with_dss.starts_with(&signed_twice));
    let mut doc3 = PdfContainer::from_bytes(with_dss.clone()).unwrap();
    let sigs3 = inspect_signatures(&mut doc3).unwrap();
    assert_eq!(sigs3.len(), 2);
    let dss3 = ibis_pdf::signature_artifacts::read_dss_documents(&mut doc3);
    assert!(!dss3.incomplete);
    assert_eq!(dss3.documents.len(), 2);

    // 4. Prepare and embed DocTimeStamp (PAdES-LTA)
    let prep_ts = prepare_document_timestamp(with_dss.clone(), "D:20261211030000Z").unwrap();
    let ts_ranges = prep_ts.signed_ranges();
    assert!(!ts_ranges[0].is_empty());
    assert!(!ts_ranges[1].is_empty());
    let with_ts = prep_ts.finish(b"\x30\x03\x02\x01\x01").unwrap();
    assert!(with_ts.starts_with(&with_dss));

    let mut doc4 = PdfContainer::from_bytes(with_ts).unwrap();
    let sigs4 = inspect_signatures(&mut doc4).unwrap();
    assert_eq!(sigs4.len(), 3);
    assert_eq!(sigs4[2].sub_filter, Some(SubFilter::EtsiRfc3161));
    assert_eq!(sigs4[2].status, ByteRangeStatus::CoversWholeFile);
}
