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
    let subject_prefix: String = list.trust_paths[0].certificates[0]
        .subject
        .chars()
        .take(24)
        .collect();
    assert_eq!(graph.matches(&subject_prefix).count(), 1);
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
