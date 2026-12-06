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
