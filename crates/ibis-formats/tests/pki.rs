// SPDX-License-Identifier: AGPL-3.0-only

use base64::{Engine, engine::general_purpose::STANDARD};
use ibis_formats::pki::{Kind, inspect};

const CERT: &[u8] = include_bytes!("../../ibis-ooxml/tests/fixtures/signatures/ocsp-issuer.der");
const CRL: &[u8] = include_bytes!("../../ibis-ooxml/tests/fixtures/signatures/revoked.crl.der");
const OCSP_REQUEST: &[u8] =
    include_bytes!("../../ibis-ooxml/tests/fixtures/signatures/ocsp-request.der");
const OCSP_RESPONSE: &[u8] =
    include_bytes!("../../ibis-ooxml/tests/fixtures/signatures/ocsp-good.der");

#[test]
fn existing_pkix_fixtures_open_by_contents() {
    for (data, kind) in [
        (CERT, Kind::Certificate),
        (CRL, Kind::Crl),
        (OCSP_REQUEST, Kind::OcspRequest),
        (OCSP_RESPONSE, Kind::OcspResponse),
    ] {
        let report = inspect(data, Some("sample.bin"), None).unwrap().unwrap();
        assert_eq!(report.objects[0].kind, kind);
        let tree = report.objects[0].asn1.as_ref().unwrap();
        assert!(tree.issue.is_none());
        assert_eq!(tree.nodes[0].end, data.len());
    }
    let response = inspect(OCSP_RESPONSE, None, None).unwrap().unwrap();
    let basic = &response.objects[0].embedded[0];
    assert!(basic.tables.iter().any(|table| {
        table
            .rows
            .iter()
            .any(|row| row.iter().any(|value| value == "good"))
    }));
}

#[test]
fn crl_serial_filter_uses_full_entry_list() {
    let report = inspect(CRL, None, None).unwrap().unwrap();
    let entries = report.objects[0]
        .tables
        .iter()
        .find(|table| table.title == "Revocation entries")
        .unwrap();
    let serial = &entries.rows[0][0];
    let report = inspect(CRL, None, Some(&format!("0x00{serial}")))
        .unwrap()
        .unwrap();
    let entries = report.objects[0]
        .tables
        .iter()
        .find(|table| table.title == "Revocation entries")
        .unwrap();
    assert_eq!(entries.total, 1);
    assert_eq!(&entries.rows[0][0], serial);
    assert!(inspect(CRL, None, Some("not hexadecimal")).is_err());
}

#[test]
fn pem_chain_offsets_are_relative_to_each_decoded_block() {
    let block = format!(
        "-----BEGIN CERTIFICATE-----\n{}\n-----END CERTIFICATE-----\n",
        STANDARD.encode(CERT)
    );
    let report = inspect(block.repeat(2).as_bytes(), None, None)
        .unwrap()
        .unwrap();
    assert!(!report.file_offsets);
    assert_eq!(report.objects.len(), 2);
    assert!(report.objects.iter().all(|o| o.kind == Kind::Certificate));
    assert_eq!(
        report.objects[1].asn1.as_ref().unwrap().nodes[0].end,
        CERT.len()
    );
    assert!(
        inspect(
            b"-----BEGIN PRIVATE KEY-----\nAAA=\n-----END PRIVATE KEY-----",
            Some("example.pem"),
            None
        )
        .unwrap()
        .is_none()
    );
}

#[test]
fn ber_offsets_and_truncation_are_preserved() {
    let data = [0x30, 0x80, 0x02, 0x01, 0x7f, 0, 0];
    let report = inspect(&data, Some("sample.asn1"), None).unwrap().unwrap();
    let tree = report.objects[0].asn1.as_ref().unwrap();
    assert!(tree.issue.is_none());
    assert_eq!(tree.nodes[0].value_offset, 2);
    assert_eq!(tree.nodes[0].value_length, 3);
    assert_eq!(tree.nodes[0].end, 7);
    assert_eq!(tree.nodes[1].offset, 2);
    let report = inspect(&data[..5], Some("sample.asn1"), None)
        .unwrap()
        .unwrap();
    let issue = report.objects[0]
        .asn1
        .as_ref()
        .unwrap()
        .issue
        .as_ref()
        .unwrap();
    assert_eq!(issue.offset, 5);
}

#[test]
fn trusted_list_requires_the_namespace_and_displays_document_claims() {
    let xml = br#"<TrustServiceStatusList xmlns="http://uri.etsi.org/02231/v2#">
      <SchemeInformation><SchemeTerritory>JP</SchemeTerritory></SchemeInformation>
      <TrustServiceProviderList><TrustServiceProvider>
        <TSPInformation><TSPName><Name>Example</Name></TSPName></TSPInformation>
        <TSPServices><TSPService><ServiceInformation>
          <ServiceName><Name>Test service</Name></ServiceName><ServiceStatus>test-status</ServiceStatus>
        </ServiceInformation></TSPService></TSPServices>
      </TrustServiceProvider></TrustServiceProviderList>
    </TrustServiceStatusList>"#;
    let report = inspect(xml, Some("list.xml"), None).unwrap().unwrap();
    let object = &report.objects[0];
    assert_eq!(object.kind, Kind::TrustedList);
    assert_eq!(object.tables[0].rows[0][1], "Test service");
    assert!(
        inspect(b"<TrustServiceStatusList/>", Some("other.xml"), None)
            .unwrap()
            .is_none()
    );
}

#[test]
fn pdf_signature_cms_uses_same_typed_view() {
    let pdf = include_bytes!("../../ibis-pdf/tests/fixtures/signatures/rsa-sha256.pdf");
    let mut doc = ibis_pdf::PdfContainer::from_bytes(pdf.to_vec()).unwrap();
    let signatures = ibis_pdf::signature::inspect_signatures(&mut doc).unwrap();
    let report = ibis_formats::pki::inspect_artifacts([ibis_formats::pki::Artifact {
        source: "PDF /Contents".into(),
        name: "signature.p7s",
        bytes: signatures[0].cms_bytes.clone(),
        zero_padded: true,
    }]);
    assert_eq!(report.objects[0].kind, Kind::Cms);
    assert!(!report.objects[0].embedded.is_empty());
    assert!(
        report.objects[0]
            .tables
            .iter()
            .any(|t| t.title == "Long-term preservation timeline")
    );
    let graph = ibis_formats::pki::timeline_graph(&report.objects[0]).unwrap();
    assert!(graph.starts_with("flowchart TD\n"));
    assert!(
        report.objects[0]
            .fields
            .iter()
            .any(|(k, _)| k == "Preservation profile")
    );
}

#[test]
fn rfc3161_request_and_rejection_have_typed_previews() {
    // TimeStampReq version 1 with a SHA-256 message imprint and certReq TRUE.
    let mut request = vec![
        0x30, 0x37, 0x02, 0x01, 0x01, 0x30, 0x2f, 0x30, 0x0b, 0x06, 0x09,
    ];
    request.extend([
        0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x01, 0x04, 0x20,
    ]);
    request.extend([0x42; 32]);
    request.extend([0x01, 0x01, 0xff]);
    let report = inspect(&request, None, None).unwrap().unwrap();
    assert_eq!(report.objects[0].kind, Kind::TimestampRequest);
    let field = report.objects[0]
        .fields
        .iter()
        .find(|(label, _)| label == "Certificates requested")
        .unwrap();
    assert_eq!(field.1, "true");

    // TimeStampResp with status 'rejection' and no token.
    let rejection = [0x30, 0x05, 0x30, 0x03, 0x02, 0x01, 0x02];
    let report = inspect(&rejection, Some("rejected.tsr"), None)
        .unwrap()
        .unwrap();
    assert_eq!(report.objects[0].kind, Kind::TimestampResponse);
}

#[test]
fn crl_page_offsets_and_serial_search_share_the_same_entries() {
    use der::{Decode, Encode};
    use x509_cert::{crl::CertificateList, serial_number::SerialNumber};

    let mut crl = CertificateList::from_der(CRL).unwrap();
    let regular_entry = crl.tbs_cert_list.revoked_certificates.as_ref().unwrap()[0].clone();
    crl.tbs_cert_list.revoked_certificates = Some(
        (1..=101)
            .map(|serial| {
                let mut entry = regular_entry.clone();
                entry.serial_number = SerialNumber::new(&[serial]).unwrap();
                entry
            })
            .collect(),
    );
    let data = crl.to_der().unwrap();
    let page = ibis_formats::pki::inspect_page(&data, None, None, 3)
        .unwrap()
        .unwrap();
    let table = page.objects[0]
        .tables
        .iter()
        .find(|table| table.title == "Revocation entries")
        .unwrap();
    assert_eq!((table.start, table.total), (100, 101));
    assert_eq!(table.rows[0][0], "65");
    let report = inspect(&data, None, Some("65")).unwrap().unwrap();
    let table = report.objects[0]
        .tables
        .iter()
        .find(|table| table.title == "Revocation entries")
        .unwrap();
    assert_eq!(table.total, 1);
    assert_eq!(table.rows[0][0], "65");
}

#[test]
fn trust_list_search_pages_all_entries_and_links_a_shared_certificate() {
    use ibis_formats::pki::inspect_trust_list;
    let cert = STANDARD.encode(CERT);
    let mut xml = String::from(
        r#"<TrustServiceStatusList xmlns="http://uri.etsi.org/02231/v2#">
        <SchemeInformation><SchemeTerritory>JP</SchemeTerritory></SchemeInformation>
        <TrustServiceProviderList><TrustServiceProvider>
        <TSPInformation><TSPName><Name>例示認証局</Name></TSPName></TSPInformation><TSPServices>"#,
    );
    use std::fmt::Write;
    for service in 1..=52 {
        write!(xml, "<TSPService><ServiceInformation><ServiceName><Name>Service {service:02}</Name></ServiceName><ServiceDigitalIdentity><DigitalId><X509Certificate>{cert}</X509Certificate></DigitalId></ServiceDigitalIdentity></ServiceInformation></TSPService>").unwrap();
    }
    xml.push_str(
        "</TSPServices></TrustServiceProvider></TrustServiceProviderList></TrustServiceStatusList>",
    );
    let report = inspect_trust_list(xml.as_bytes(), None, "例示認証局", 2)
        .unwrap()
        .unwrap();
    let list = &report.objects[0];
    assert_eq!((list.tables[0].start, list.tables[0].total), (50, 52));
    assert_eq!(
        list.trust_paths[0].steps,
        ["JP", "例示認証局", "Service 51"]
    );
    assert_eq!(
        list.trust_paths[0].certificates[0].embedded,
        list.trust_paths[1].certificates[0].embedded
    );
    assert_eq!(list.embedded.len(), 1);
    let graph = ibis_formats::pki::trust_graph(list).unwrap();
    let certificate = &list.trust_paths[0].certificates[0];
    assert_eq!(
        certificate.common_name.as_deref(),
        Some("ibisOffice synthetic OCSP issuer")
    );
    assert_eq!(graph.matches("ibisOffice synthetic").count(), 1);
    assert!(graph.contains(&certificate.sha256[..10]));
    assert!(matches!(
        ibis_formats::mermaid::render_mermaid(&graph),
        Some(ibis_formats::mermaid::MermaidOutput::Svg { .. })
    ));
    let hash = &list.trust_paths[0].certificates[0].sha256;
    let report = inspect_trust_list(xml.as_bytes(), None, hash, 1)
        .unwrap()
        .unwrap();
    assert_eq!(report.objects[0].tables[0].total, 52);
    let report = inspect_trust_list(xml.as_bytes(), None, "service 52", 1)
        .unwrap()
        .unwrap();
    assert_eq!(report.objects[0].tables[0].rows[0][1], "Service 52");
}

#[test]
fn adobe_identity_can_be_found_past_the_first_page() {
    use ibis_pdf::cos::{CosDict, CosObj, CosString, StreamData};
    use ibis_pdf::{PdfContainer, SaveMode};

    let cert = STANDARD.encode(CERT);
    let mut xml = String::from("<SecuritySettings><TrustedIdentities>");
    xml.push_str(&"<Identity><Trust><Root>0</Root></Trust></Identity>".repeat(55));
    xml.push_str(&format!("<Identity><Certificate>{cert}</Certificate><Trust><Root>1</Root></Trust></Identity></TrustedIdentities></SecuritySettings>"));
    let report = ibis_formats::pki::inspect_trust_list(xml.as_bytes(), None, "", 2)
        .unwrap()
        .unwrap();
    let list = &report.objects[0];
    assert_eq!(list.tables[0].total, 56);
    let hash = &list.trust_paths[5].certificates[0].sha256;
    let report = ibis_formats::pki::inspect_trust_list(xml.as_bytes(), None, hash, 1)
        .unwrap()
        .unwrap();
    assert_eq!(report.objects[0].tables[0].total, 1);

    let mut pdf = PdfContainer::from_bytes(
        include_bytes!("../../ibis-pdf/tests/fixtures/signatures/rsa-sha256.pdf").as_slice(),
    )
    .unwrap();
    let (id, mut catalog) = pdf.catalog().unwrap();
    let xml = pdf.alloc_object(CosObj::Stream {
        dict: CosDict::new(),
        data: StreamData::Owned {
            bytes: xml.into_bytes(),
            encoded: false,
        },
    });
    let mut files = CosDict::new();
    files.set(b"F", CosObj::Ref(xml));
    let mut attachment = CosDict::new();
    attachment.set(
        b"F",
        CosObj::Str(CosString::Literal(b"trust-list.xml".to_vec())),
    );
    attachment.set(b"EF", CosObj::Dict(files));
    catalog.set(b"AF", CosObj::Array(vec![CosObj::Dict(attachment)]));
    pdf.set_object(id, CosObj::Dict(catalog));
    let package = pdf.save(SaveMode::Incremental).unwrap();
    let report = ibis_formats::pki::inspect_trust_list(
        &package,
        Some("list.acrobatsecuritysettings"),
        hash,
        1,
    )
    .unwrap()
    .unwrap();
    assert_eq!(report.objects[0].tables[0].total, 1);
    assert_eq!(report.objects[0].source, "PDF attachment 1");
}

#[test]
fn etsi_pointer_links_a_territory_to_its_published_certificate() {
    let cert = STANDARD.encode(CERT);
    let xml = format!(
        r#"<TrustServiceStatusList xmlns="http://uri.etsi.org/02231/v2#">
        <SchemeInformation><SchemeTerritory>EU</SchemeTerritory><PointersToOtherTSL>
          <OtherTSLPointer><ServiceDigitalIdentities><ServiceDigitalIdentity><DigitalId>
            <X509Certificate>{cert}</X509Certificate>
          </DigitalId></ServiceDigitalIdentity></ServiceDigitalIdentities>
          <TSLLocation>https://example.invalid/tsl.xml</TSLLocation>
          <AdditionalInformation><OtherInformation><SchemeTerritory>AT</SchemeTerritory></OtherInformation></AdditionalInformation>
          </OtherTSLPointer>
        </PointersToOtherTSL></SchemeInformation></TrustServiceStatusList>"#
    );
    let report = ibis_formats::pki::inspect_trust_list(xml.as_bytes(), None, "tsl.xml", 1)
        .unwrap()
        .unwrap();
    let list = &report.objects[0];
    assert_eq!(list.trust_paths[0].steps, ["EU", "AT"]);
    assert_eq!(
        list.trust_paths[0].published_location.as_deref(),
        Some("https://example.invalid/tsl.xml")
    );
    assert_eq!(list.trust_paths[0].certificates.len(), 1);
    assert_eq!(list.embedded[0].kind, Kind::Certificate);
}

#[test]
fn public_source_checks_expected_format_and_limits_before_opening() {
    use ibis_formats::pki::{inspect_public_source, public_sources};
    let source = public_sources()
        .iter()
        .find(|source| source.id == "gpki-bridge")
        .unwrap();
    let report = inspect_public_source(source, CERT, 0).unwrap();
    assert_eq!(report.objects[0].kind, Kind::Certificate);
    assert!(
        report.objects[0]
            .fields
            .iter()
            .any(|(label, value)| label == "Official source" && value == &source.url)
    );
    assert!(inspect_public_source(source, CRL, 0).is_err());
    assert!(inspect_public_source(source, &vec![0; source.limit + 1], 0).is_err());
}

#[test]
fn pqc_mldsa65_certificate_reports_post_quantum_profile_and_sizes() {
    use der::{
        Decode, Encode,
        asn1::{BitString, ObjectIdentifier},
    };
    use x509_cert::{
        Certificate,
        spki::{AlgorithmIdentifierOwned, SubjectPublicKeyInfoOwned},
    };

    let mldsa65 = ObjectIdentifier::new_unwrap("2.16.840.1.101.3.4.3.18");
    let mut cert = Certificate::from_der(CERT).unwrap();
    let alg = AlgorithmIdentifierOwned {
        oid: mldsa65,
        parameters: None,
    };
    cert.signature_algorithm = alg.clone();
    cert.tbs_certificate.signature = alg.clone();
    cert.tbs_certificate.subject_public_key_info = SubjectPublicKeyInfoOwned {
        algorithm: alg,
        subject_public_key: BitString::from_bytes(&[0xAB; 1952]).unwrap(),
    };
    cert.signature = BitString::from_bytes(&[0xCD; 3309]).unwrap();

    let der = cert.to_der().unwrap();
    let report = inspect(&der, Some("mldsa65.cer"), None).unwrap().unwrap();
    let obj = &report.objects[0];
    let field = |name: &str| {
        obj.fields
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    };
    assert_eq!(
        field("Signature algorithm"),
        Some("ML-DSA-65 (2.16.840.1.101.3.4.3.18)")
    );
    assert_eq!(field("Signature size (bytes)"), Some("3309"));
    assert_eq!(
        field("Cryptographic profile"),
        Some("Post-quantum · NIST Level 3")
    );
    assert!(obj.warnings.is_empty());
}

#[test]
fn catalyst_dual_key_certificate_displays_primary_and_alternative_table() {
    use der::{
        Decode, Encode,
        asn1::{BitString, ObjectIdentifier, OctetString},
    };
    use x509_cert::{
        Certificate,
        ext::Extension,
        spki::{AlgorithmIdentifierOwned, SubjectPublicKeyInfoOwned},
    };

    let mldsa65 = ObjectIdentifier::new_unwrap("2.16.840.1.101.3.4.3.18");
    let alt_spki = SubjectPublicKeyInfoOwned {
        algorithm: AlgorithmIdentifierOwned {
            oid: mldsa65,
            parameters: None,
        },
        subject_public_key: BitString::from_bytes(&[0x11; 1952]).unwrap(),
    };
    let alt_sig_alg = AlgorithmIdentifierOwned {
        oid: mldsa65,
        parameters: None,
    };
    let alt_sig_val = BitString::from_bytes(&[0x22; 3309]).unwrap();

    let mut cert = Certificate::from_der(CERT).unwrap();
    let exts = cert.tbs_certificate.extensions.get_or_insert_with(Vec::new);
    exts.push(Extension {
        extn_id: ObjectIdentifier::new_unwrap("2.5.29.72"),
        critical: false,
        extn_value: OctetString::new(alt_spki.to_der().unwrap()).unwrap(),
    });
    exts.push(Extension {
        extn_id: ObjectIdentifier::new_unwrap("2.5.29.73"),
        critical: false,
        extn_value: OctetString::new(alt_sig_alg.to_der().unwrap()).unwrap(),
    });
    exts.push(Extension {
        extn_id: ObjectIdentifier::new_unwrap("2.5.29.74"),
        critical: false,
        extn_value: OctetString::new(alt_sig_val.to_der().unwrap()).unwrap(),
    });

    let der = cert.to_der().unwrap();
    let report = inspect(&der, Some("catalyst.cer"), None).unwrap().unwrap();
    let obj = &report.objects[0];
    let profile = obj
        .fields
        .iter()
        .find(|(k, _)| k == "Cryptographic profile")
        .map(|(_, v)| v.as_str());
    assert_eq!(
        profile,
        Some("Hybrid (classical + PQC) · NIST Level 3 · Catalyst dual-key")
    );
    let table = obj
        .tables
        .iter()
        .find(|t| t.title == "Dual-key / Catalyst profile")
        .unwrap();
    assert_eq!(table.rows.len(), 2);
    assert_eq!(table.rows[0][0], "Primary");
    assert_eq!(table.rows[1][0], "Alternative (Catalyst)");
    assert!(table.rows[1][1].contains("ML-DSA-65"));
    assert_eq!(table.rows[1][4], "3309");
}

#[test]
fn ct_embedded_sct_extension_decodes_entries_and_warns_on_malformed() {
    use der::{
        Decode, Encode,
        asn1::{ObjectIdentifier, OctetString},
    };
    use x509_cert::{Certificate, ext::Extension};

    // Build a single RFC 6962 v1 SCT: timestamp = 2026-01-01 00:00:00.000 UTC (1767225600000 ms)
    let mut sct = Vec::new();
    sct.push(0); // v1
    sct.extend_from_slice(&[0x55; 32]); // log_id
    sct.extend_from_slice(&1_767_225_600_000u64.to_be_bytes());
    sct.extend_from_slice(&0u16.to_be_bytes()); // extensions len = 0
    sct.push(4); // SHA-256
    sct.push(3); // ECDSA
    sct.extend_from_slice(&64u16.to_be_bytes()); // sig len = 64
    sct.extend_from_slice(&[0xAA; 64]);

    let mut list = Vec::new();
    let entry_len = (2 + sct.len()) as u16;
    list.extend_from_slice(&entry_len.to_be_bytes());
    list.extend_from_slice(&(sct.len() as u16).to_be_bytes());
    list.extend_from_slice(&sct);

    let outer = OctetString::new(list).unwrap().to_der().unwrap();
    let mut cert = Certificate::from_der(CERT).unwrap();
    cert.tbs_certificate
        .extensions
        .get_or_insert_with(Vec::new)
        .push(Extension {
            extn_id: ObjectIdentifier::new_unwrap("1.3.6.1.4.1.11129.2.4.2"),
            critical: false,
            extn_value: OctetString::new(outer).unwrap(),
        });

    let der = cert.to_der().unwrap();
    let report = inspect(&der, Some("with-sct.cer"), None).unwrap().unwrap();
    let obj = &report.objects[0];
    let table = obj
        .tables
        .iter()
        .find(|t| t.title == "Signed Certificate Timestamps (CT)")
        .unwrap();
    assert_eq!(table.rows.len(), 1);
    assert_eq!(table.rows[0][0], "v1");
    assert_eq!(table.rows[0][2], "2026-01-01 00:00:00.000 UTC");
    assert_eq!(table.rows[0][3], "ECDSA with SHA-256");
    assert_eq!(table.rows[0][4], "64");

    // Malformed SCT extension produces a warning without failing inspection.
    let mut bad_cert = Certificate::from_der(CERT).unwrap();
    bad_cert
        .tbs_certificate
        .extensions
        .get_or_insert_with(Vec::new)
        .push(Extension {
            extn_id: ObjectIdentifier::new_unwrap("1.3.6.1.4.1.11129.2.4.2"),
            critical: false,
            extn_value: OctetString::new(vec![0x04, 0x03, 0x00, 0xFF, 0x01]).unwrap(),
        });
    let bad_report = inspect(&bad_cert.to_der().unwrap(), Some("bad-sct.cer"), None)
        .unwrap()
        .unwrap();
    assert!(
        bad_report.objects[0]
            .warnings
            .iter()
            .any(|w| w.contains("CT SCT"))
    );
}

#[test]
fn weak_legacy_sha1_certificate_reports_warning() {
    use der::{Decode, Encode, asn1::ObjectIdentifier};
    use x509_cert::{Certificate, spki::AlgorithmIdentifierOwned};

    let sha1_rsa = ObjectIdentifier::new_unwrap("1.2.840.113549.1.1.5");
    let mut cert = Certificate::from_der(CERT).unwrap();
    cert.signature_algorithm = AlgorithmIdentifierOwned {
        oid: sha1_rsa,
        parameters: None,
    };
    let report = inspect(&cert.to_der().unwrap(), Some("sha1.cer"), None)
        .unwrap()
        .unwrap();
    let obj = &report.objects[0];
    let profile = obj
        .fields
        .iter()
        .find(|(k, _)| k == "Cryptographic profile")
        .map(|(_, v)| v.as_str());
    assert_eq!(profile, Some("Legacy / weak"));
    assert!(
        obj.warnings
            .iter()
            .any(|w| w.contains("sha1WithRSAEncryption"))
    );
}
fn build_mtc_proof_bytes(
    start: u64,
    end: u64,
    siblings: &[[u8; 32]],
    cosigs: &[(&[u8], usize)],
) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&start.to_be_bytes());
    out.extend_from_slice(&end.to_be_bytes());
    let proof_len = (siblings.len() * 32) as u16;
    out.extend_from_slice(&proof_len.to_be_bytes());
    for s in siblings {
        out.extend_from_slice(s);
    }
    let mut sigs_buf = Vec::new();
    for &(id, sig_len) in cosigs {
        sigs_buf.push(id.len() as u8);
        sigs_buf.extend_from_slice(id);
        sigs_buf.extend_from_slice(&(sig_len as u16).to_be_bytes());
        sigs_buf.extend(std::iter::repeat_n(0xEE, sig_len));
    }
    out.extend_from_slice(&(sigs_buf.len() as u16).to_be_bytes());
    out.extend_from_slice(&sigs_buf);
    out
}

#[test]
fn mtc_landmark_relative_certificate_decodes_proof_geometry_and_mermaid() {
    use der::{
        Decode, Encode,
        asn1::{BitString, ObjectIdentifier},
    };
    use x509_cert::{Certificate, serial_number::SerialNumber, spki::AlgorithmIdentifierOwned};

    let mtc_oid = ObjectIdentifier::new_unwrap("1.3.6.1.4.1.44363.47.1");
    let proof_bytes = build_mtc_proof_bytes(4, 8, &[[0x11; 32], [0x22; 32]], &[]);
    let mut cert = Certificate::from_der(CERT).unwrap();
    let alg = AlgorithmIdentifierOwned {
        oid: mtc_oid,
        parameters: None,
    };
    cert.signature_algorithm = alg.clone();
    cert.tbs_certificate.signature = alg;
    cert.tbs_certificate.serial_number = SerialNumber::new(&[5]).unwrap();
    cert.signature = BitString::from_bytes(&proof_bytes).unwrap();

    let report = inspect(&cert.to_der().unwrap(), Some("landmark.mtc.cer"), None)
        .unwrap()
        .unwrap();
    let obj = &report.objects[0];
    let field = |name: &str| {
        obj.fields
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    };
    assert_eq!(
        field("Signature algorithm"),
        Some("id-alg-mtcProof (draft) (1.3.6.1.4.1.44363.47.1)")
    );
    assert_eq!(field("MTC mode"), Some("Landmark-relative (signatureless)"));
    assert_eq!(field("MTC subtree range"), Some("[4, 8) · 4 entries"));
    assert_eq!(field("MTC log index (serial)"), Some("5"));
    assert!(
        field("MTC proof geometry")
            .unwrap()
            .starts_with("Valid RFC 9162 subtree path")
    );
    assert!(obj.warnings.is_empty());

    let proof_table = obj
        .tables
        .iter()
        .find(|t| t.title == "MTC Merkle inclusion proof")
        .unwrap();
    assert_eq!(proof_table.rows.len(), 2);
    assert_eq!(proof_table.rows[0][1], "Left sibling (p || r)");
    assert_eq!(proof_table.rows[1][1], "Right sibling (r || p)");

    let cmp_table = obj
        .tables
        .iter()
        .find(|t| t.title == "MTC authentication overhead comparison")
        .unwrap();
    assert_eq!(cmp_table.rows.len(), 4);
    assert_eq!(cmp_table.rows[0][1], proof_bytes.len().to_string());

    let graph = ibis_formats::pki::mtc_merkle_graph(obj).unwrap();
    assert!(graph.starts_with("flowchart BT\n"));
    assert!(graph.contains("Leaf index 5"));
    assert!(graph.contains("Landmark Subtree [4, 8)"));
}

#[test]
fn mtc_standalone_cosigned_and_invalid_proof_are_reported() {
    use der::{
        Decode, Encode,
        asn1::{BitString, ObjectIdentifier},
    };
    use x509_cert::{Certificate, serial_number::SerialNumber, spki::AlgorithmIdentifierOwned};

    let mtc_oid = ObjectIdentifier::new_unwrap("1.3.6.1.4.1.44363.47.0");
    // Subtree [8, 13): size 5, index 10 -> fn=2, sn=4 -> 3 steps (Right, Left, Right)
    let proof_bytes = build_mtc_proof_bytes(
        8,
        13,
        &[[0xAA; 32], [0xBB; 32], [0xCC; 32]],
        &[(&[0x01, 0x02, 0x03], 64), (&[0x04, 0x05], 3309)],
    );
    let mut cert = Certificate::from_der(CERT).unwrap();
    let alg = AlgorithmIdentifierOwned {
        oid: mtc_oid,
        parameters: None,
    };
    cert.signature_algorithm = alg.clone();
    cert.tbs_certificate.signature = alg;
    cert.tbs_certificate.serial_number = SerialNumber::new(&[10]).unwrap();
    cert.signature = BitString::from_bytes(&proof_bytes).unwrap();

    let report = inspect(&cert.to_der().unwrap(), Some("standalone.mtc.cer"), None)
        .unwrap()
        .unwrap();
    let obj = &report.objects[0];
    assert!(
        obj.fields
            .iter()
            .any(|(k, v)| k == "MTC mode" && v == "Standalone (cosigned subtree)")
    );
    let cosig_table = obj
        .tables
        .iter()
        .find(|t| t.title == "MTC cosigner signatures")
        .unwrap();
    assert_eq!(cosig_table.rows.len(), 2);
    assert_eq!(cosig_table.rows[0][2], "64");
    assert_eq!(cosig_table.rows[1][2], "3309");

    // Out-of-range serial index triggers a geometry warning without failing inspection.
    cert.tbs_certificate.serial_number = SerialNumber::new(&[99]).unwrap();
    let bad = inspect(&cert.to_der().unwrap(), Some("bad-index.mtc.cer"), None)
        .unwrap()
        .unwrap();
    assert!(
        bad.objects[0]
            .warnings
            .iter()
            .any(|w| w.contains("outside subtree"))
    );
}
#[test]
fn sigstore_bundle_decodes_fulcio_cert_rekor_tlog_slsa_and_mermaid() {
    use der::{
        Decode, Encode,
        asn1::{ObjectIdentifier, OctetString},
    };
    use x509_cert::{Certificate, ext::Extension};

    // Embed a Fulcio OIDC Issuer (1.3.6.1.4.1.57264.1.8) extension in the synthetic cert.
    let mut fulcio_cert = Certificate::from_der(CERT).unwrap();
    let issuer_utf8 = der::asn1::Utf8StringRef::new("https://token.actions.githubusercontent.com")
        .unwrap()
        .to_der()
        .unwrap();
    fulcio_cert
        .tbs_certificate
        .extensions
        .get_or_insert_with(Vec::new)
        .push(Extension {
            extn_id: ObjectIdentifier::new_unwrap("1.3.6.1.4.1.57264.1.8"),
            critical: false,
            extn_value: OctetString::new(issuer_utf8).unwrap(),
        });
    let cert_b64 = STANDARD.encode(fulcio_cert.to_der().unwrap());

    let statement = serde_json::json!({
        "_type": "https://in-toto.io/Statement/v1",
        "subject": [{
            "name": "desktop-linux-x64-ci.AppImage",
            "digest": { "sha256": "deadbeef0123456789" }
        }],
        "predicateType": "https://slsa.dev/provenance/v1",
        "predicate": {
            "buildDefinition": {
                "buildType": "https://actions.github.io/buildtypes/workflow/v1"
            },
            "runDetails": {
                "builder": {
                    "id": "https://github.com/actions/runner/github-hosted"
                },
                "metadata": {
                    "invocationId": "https://github.com/sorane-dev/docs/actions/runs/12345"
                }
            }
        }
    });
    let payload_b64 = STANDARD.encode(statement.to_string().as_bytes());
    let sig_b64 = STANDARD.encode([0xABu8; 64]);
    let log_id_b64 = STANDARD.encode([0x33u8; 32]);

    let bundle = serde_json::json!({
        "mediaType": "application/vnd.dev.sigstore.bundle.v0.3+json",
        "verificationMaterial": {
            "certificate": { "rawBytes": cert_b64 },
            "tlogEntries": [{
                "logIndex": "987654321",
                "logId": { "keyId": log_id_b64 },
                "kindVersion": { "kind": "dsse", "version": "0.0.1" },
                "integratedTime": "1767225600",
                "inclusionProof": {
                    "logIndex": "987654321",
                    "treeSize": "1000000000",
                    "hashes": ["AAAA", "BBBB", "CCCC"]
                }
            }]
        },
        "dsseEnvelope": {
            "payloadType": "application/vnd.in-toto+json",
            "payload": payload_b64,
            "signatures": [{ "keyid": "", "sig": sig_b64 }]
        }
    });

    // Test JSONL (two bundles, as produced by `gh attestation`).
    let jsonl = format!("{bundle}\n{bundle}\n");
    let report = inspect(jsonl.as_bytes(), Some("app.intoto.jsonl"), None)
        .unwrap()
        .unwrap();
    assert_eq!(report.objects.len(), 2);
    let obj = &report.objects[0];
    assert_eq!(obj.kind, Kind::SigstoreBundle);
    assert_eq!(obj.embedded.len(), 1);
    assert_eq!(obj.embedded[0].kind, Kind::Certificate);

    let field = |name: &str| {
        obj.fields
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    };
    assert_eq!(
        field("Fulcio OIDC Issuer"),
        Some("https://token.actions.githubusercontent.com")
    );
    assert_eq!(
        field("SLSA builder ID"),
        Some("https://github.com/actions/runner/github-hosted")
    );
    assert_eq!(
        field("Predicate type"),
        Some("https://slsa.dev/provenance/v1")
    );

    let subjects = obj
        .tables
        .iter()
        .find(|t| t.title == "Attested subjects")
        .unwrap();
    assert_eq!(subjects.rows[0][0], "desktop-linux-x64-ci.AppImage");
    assert_eq!(subjects.rows[0][1], "sha256");

    let tlog = obj
        .tables
        .iter()
        .find(|t| t.title == "Transparency log entries (Rekor)")
        .unwrap();
    assert_eq!(tlog.rows[0][0], "987654321");
    assert_eq!(tlog.rows[0][4], "3");

    let graph = ibis_formats::pki::attestation_graph(obj).unwrap();
    assert!(graph.starts_with("flowchart LR\n"));
    assert!(graph.contains("Rekor log #987654321"));

    // Ordinary JSON and CycloneDX JSON must not be captured by the PKI attestation inspector.
    assert!(
        inspect(
            br#"{"bomFormat":"CycloneDX","specVersion":"1.6"}"#,
            Some("sbom.json"),
            None
        )
        .unwrap()
        .is_none()
    );
}
#[test]
fn jwks_redacts_private_material_and_classifies_pqc_and_weak_keys() {
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;

    // 1024-bit RSA modulus (MSB set -> 1024 bits)
    let mut rsa1024_n = vec![0x80u8];
    rsa1024_n.extend(std::iter::repeat_n(0x11u8, 127));
    let n_b64 = URL_SAFE_NO_PAD.encode(&rsa1024_n);
    let secret_marker = "SUPER_SECRET_PRIVATE_EXPONENT_MUST_NOT_LEAK";
    let pqc_pub = URL_SAFE_NO_PAD.encode([0xABu8; 1952]);

    let jwks = serde_json::json!({
        "keys": [
            {
                "kty": "RSA",
                "kid": "legacy-rsa",
                "use": "sig",
                "alg": "RS256",
                "n": n_b64,
                "e": "AQAB",
                "d": secret_marker
            },
            {
                "kty": "AKP",
                "kid": "pqc-signing",
                "alg": "ML-DSA-65",
                "pub": pqc_pub
            },
            {
                "kty": "EC",
                "kid": "ec-key",
                "crv": "P-256",
                "x": "AAAA",
                "y": "BBBB"
            }
        ]
    });

    let serialized = jwks.to_string();
    let report = inspect(serialized.as_bytes(), Some("keys.jwks"), None)
        .unwrap()
        .unwrap();
    let obj = &report.objects[0];
    assert_eq!(obj.kind, Kind::JwkSet);

    // Ensure private key material never appears anywhere in the serialized report.
    let report_json = serde_json::to_string(&report).unwrap();
    assert!(!report_json.contains(secret_marker));
    assert!(obj.warnings.iter().any(|w| w.contains("redacted")));
    assert!(obj.warnings.iter().any(|w| w.contains("weak")));

    let table = obj
        .tables
        .iter()
        .find(|t| t.title == "JWK Set keys")
        .unwrap();
    assert_eq!(table.rows.len(), 3);
    assert_eq!(table.rows[0][4], "1024 bits");
    assert_eq!(table.rows[0][5], "Private / symmetric (redacted)");
    assert_eq!(table.rows[0][6], "Legacy / weak");
    assert_eq!(table.rows[1][4], "1952 bytes (pub)");
    assert_eq!(table.rows[1][6], "Post-quantum");
    assert_eq!(table.rows[2][6], "Classical (quantum-vulnerable)");
}

fn push_ssh_str(buf: &mut Vec<u8>, data: &[u8]) {
    buf.extend_from_slice(&(data.len() as u32).to_be_bytes());
    buf.extend_from_slice(data);
}

#[test]
fn openssh_public_keys_and_certificates_decode_attributes_and_warn_on_legacy() {
    // 1. OpenSSH Ed25519 + legacy DSA public keys
    let mut ed_blob = Vec::new();
    push_ssh_str(&mut ed_blob, b"ssh-ed25519");
    push_ssh_str(&mut ed_blob, &[0x42u8; 32]);

    let mut dsa_blob = Vec::new();
    push_ssh_str(&mut dsa_blob, b"ssh-dss");
    push_ssh_str(&mut dsa_blob, &[0x01; 128]);

    let authorized = format!(
        "ssh-ed25519 {} alice@example\nssh-dss {} legacy@example\n",
        STANDARD.encode(&ed_blob),
        STANDARD.encode(&dsa_blob),
    );
    let report = inspect(authorized.as_bytes(), Some("id_ed25519.pub"), None)
        .unwrap()
        .unwrap();
    assert_eq!(report.objects.len(), 2);
    assert_eq!(report.objects[0].kind, Kind::SshKey);
    assert!(
        report.objects[0]
            .fields
            .iter()
            .any(|(k, v)| k == "Fingerprint (SHA-256)" && v.starts_with("SHA256:"))
    );
    assert!(
        report.objects[1]
            .warnings
            .iter()
            .any(|w| w.contains("ssh-dss"))
    );

    // 2. OpenSSH Ed25519 user certificate signed with legacy ssh-rsa
    let mut cert_blob = Vec::new();
    push_ssh_str(&mut cert_blob, b"ssh-ed25519-cert-v01@openssh.com");
    push_ssh_str(&mut cert_blob, &[0x99; 32]); // nonce
    push_ssh_str(&mut cert_blob, &[0x42; 32]); // ed25519 pubkey
    cert_blob.extend_from_slice(&42u64.to_be_bytes()); // serial
    cert_blob.extend_from_slice(&1u32.to_be_bytes()); // user cert
    push_ssh_str(&mut cert_blob, b"alice-2026"); // key_id
    let mut principals = Vec::new();
    push_ssh_str(&mut principals, b"alice");
    push_ssh_str(&mut principals, b"deploy");
    push_ssh_str(&mut cert_blob, &principals);
    cert_blob.extend_from_slice(&1_767_225_600u64.to_be_bytes()); // 2026-01-01 00:00:00 UTC
    cert_blob.extend_from_slice(&1_767_312_000u64.to_be_bytes()); // 2026-01-02 00:00:00 UTC
    push_ssh_str(&mut cert_blob, &[]); // critical options
    let mut exts = Vec::new();
    push_ssh_str(&mut exts, b"permit-pty");
    push_ssh_str(&mut exts, &[]);
    push_ssh_str(&mut cert_blob, &exts);
    push_ssh_str(&mut cert_blob, &[]); // reserved
    push_ssh_str(&mut cert_blob, &ed_blob); // signing CA key
    let mut sig = Vec::new();
    push_ssh_str(&mut sig, b"ssh-rsa");
    push_ssh_str(&mut sig, &[0xCC; 256]);
    push_ssh_str(&mut cert_blob, &sig);

    let cert_line = format!(
        "ssh-ed25519-cert-v01@openssh.com {} cert@example\n",
        STANDARD.encode(&cert_blob)
    );
    let cert_report = inspect(cert_line.as_bytes(), Some("id_ed25519-cert.pub"), None)
        .unwrap()
        .unwrap();
    let obj = &cert_report.objects[0];
    assert_eq!(obj.kind, Kind::SshCertificate);
    let field = |name: &str| {
        obj.fields
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    };
    assert_eq!(field("Certificate type"), Some("User certificate (1)"));
    assert_eq!(field("Key ID"), Some("alice-2026"));
    assert_eq!(field("Valid principals"), Some("alice, deploy"));
    assert_eq!(field("Valid after (UTC)"), Some("2026-01-01 00:00:00 UTC"));
    assert_eq!(field("Valid before (UTC)"), Some("2026-01-02 00:00:00 UTC"));
    assert_eq!(field("Extensions"), Some("permit-pty"));
    assert_eq!(field("Cryptographic profile"), Some("Legacy / weak"));
    assert!(obj.warnings.iter().any(|w| w.contains("ssh-rsa")));
}

#[test]
fn preview_graph_renders_valid_svg_for_mtc_and_cms_timeline() {
    use der::{
        Decode, Encode,
        asn1::{BitString, ObjectIdentifier},
    };
    use x509_cert::{Certificate, serial_number::SerialNumber, spki::AlgorithmIdentifierOwned};

    // 1. MTC Merkle inclusion graph -> SVG
    let mtc_oid = ObjectIdentifier::new_unwrap("1.3.6.1.4.1.44363.47.1");
    let proof_bytes = build_mtc_proof_bytes(4, 8, &[[0x11; 32], [0x22; 32]], &[]);
    let mut cert = Certificate::from_der(CERT).unwrap();
    let alg = AlgorithmIdentifierOwned {
        oid: mtc_oid,
        parameters: None,
    };
    cert.signature_algorithm = alg.clone();
    cert.tbs_certificate.signature = alg;
    cert.tbs_certificate.serial_number = SerialNumber::new(&[5]).unwrap();
    cert.signature = BitString::from_bytes(&proof_bytes).unwrap();
    let mtc_report = inspect(&cert.to_der().unwrap(), Some("m.cer"), None)
        .unwrap()
        .unwrap();
    let mtc_graph = ibis_formats::pki::preview_graph(&mtc_report.objects[0]).unwrap();
    assert!(matches!(
        ibis_formats::mermaid::render_mermaid(&mtc_graph),
        Some(ibis_formats::mermaid::MermaidOutput::Svg { .. })
    ));

    // 2. PDF CMS preservation timeline -> SVG
    let pdf = include_bytes!("../../ibis-pdf/tests/fixtures/signatures/rsa-sha256.pdf");
    let mut doc = ibis_pdf::PdfContainer::from_bytes(pdf.to_vec()).unwrap();
    let signatures = ibis_pdf::signature::inspect_signatures(&mut doc).unwrap();
    let cms_report = ibis_formats::pki::inspect_artifacts([ibis_formats::pki::Artifact {
        source: "PDF /Contents".into(),
        name: "signature.p7s",
        bytes: signatures[0].cms_bytes.clone(),
        zero_padded: true,
    }]);
    let cms_graph = ibis_formats::pki::preview_graph(&cms_report.objects[0]).unwrap();
    assert!(matches!(
        ibis_formats::mermaid::render_mermaid(&cms_graph),
        Some(ibis_formats::mermaid::MermaidOutput::Svg { .. })
    ));
}
