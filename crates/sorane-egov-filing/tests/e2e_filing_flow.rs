use std::collections::BTreeMap;
use std::sync::Arc;

use ibis_ooxml::signature::{Check, verify_standalone_xml_signatures};
use ibis_ooxml::zip::Archive;
use rsa::Pkcs1v15Sign;
use rsa::pkcs8::DecodePrivateKey;
use sha2::{Digest, Sha256};
use sorane_egov_filing::{
    AttachmentEntry, DynamicFormSchema, EgovApiConfig, EgovFilingClient, FilingError, FormEntry,
    PackageManifest, SignatureMode, XmlSigner, fill_skeleton_xml,
};
use sorane_http::{HttpRequest, HttpResponse, SyncHttpTransport};

const TEST_KEY_DER: &[u8] =
    include_bytes!("../../ibis-pdf/tests/fixtures/signatures/synthetic-signing-key.der");
const TEST_CERT_DER: &[u8] =
    include_bytes!("../../ibis-pdf/tests/fixtures/signatures/synthetic-signing-cert.der");

struct SyntheticSigner(rsa::RsaPrivateKey);
impl XmlSigner for SyntheticSigner {
    fn sign_rsa_sha256(&self, signed_info_c14n: &[u8]) -> Result<Vec<u8>, FilingError> {
        let digest = Sha256::digest(signed_info_c14n);
        self.0
            .sign(Pkcs1v15Sign::new::<Sha256>(), &digest)
            .map_err(|e| FilingError::Signing(e.to_string()))
    }
    fn certificate_der(&self) -> &[u8] {
        TEST_CERT_DER
    }
}

struct MockApiTransport {
    responses: std::cell::RefCell<Vec<HttpResponse>>,
}

impl SyncHttpTransport for MockApiTransport {
    fn send(&self, _req: &HttpRequest<'_>) -> Result<HttpResponse, String> {
        Ok(self.responses.borrow_mut().remove(0))
    }
}

#[test]
fn end_to_end_skeleton_xsd_vc_sign_package_submit_and_download() {
    let skeleton_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<雇用保険資格取得届 xmlns="urn:egov:labor:4950086801020000">
  <事業所番号/>
  <被保険者>
    <被保険者氏名/>
    <個人番号/>
    <生年月日>
      <元号/>
      <年/>
      <月/>
      <日/>
    </生年月日>
    <取得区分/>
  </被保険者>
</雇用保険資格取得届>"#;

    let xsd_bytes = r#"<?xml version="1.0" encoding="UTF-8"?>
<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
  <xs:element name="雇用保険資格取得届">
    <xs:complexType>
      <xs:sequence>
        <xs:element name="事業所番号" type="xs:string" minOccurs="1"/>
        <xs:element name="被保険者">
          <xs:complexType>
            <xs:sequence>
              <xs:element name="被保険者氏名" type="xs:string" minOccurs="1"/>
              <xs:element name="個人番号" type="xs:string" minOccurs="1"/>
              <xs:element name="生年月日">
                <xs:complexType>
                  <xs:sequence>
                    <xs:element name="元号" type="xs:string" minOccurs="1"/>
                    <xs:element name="年" type="xs:string" minOccurs="1"/>
                    <xs:element name="月" type="xs:string" minOccurs="1"/>
                    <xs:element name="日" type="xs:string" minOccurs="1"/>
                  </xs:sequence>
                </xs:complexType>
              </xs:element>
              <xs:element name="取得区分" minOccurs="1">
                <xs:simpleType>
                  <xs:restriction base="xs:string">
                    <xs:enumeration value="1">
                      <xs:annotation><xs:documentation>新規</xs:documentation></xs:annotation>
                    </xs:enumeration>
                  </xs:restriction>
                </xs:simpleType>
              </xs:element>
            </xs:sequence>
          </xs:complexType>
        </xs:element>
      </xs:sequence>
    </xs:complexType>
  </xs:element>
</xs:schema>"#;

    let transport = MockApiTransport {
        responses: std::cell::RefCell::new(vec![
            HttpResponse {
                status: 200,
                body: skeleton_xml.as_bytes().to_vec(),
            },
            HttpResponse {
                status: 200,
                body: r#"{"arrive_id":"202612119999","status":"受付完了"}"#
                    .as_bytes()
                    .to_vec(),
            },
            HttpResponse {
                status: 200,
                body: r#"{"arrive_id":"202612119999","status":"手続終了"}"#
                    .as_bytes()
                    .to_vec(),
            },
            HttpResponse {
                status: 200,
                body: b"PK\x03\x04KOBUNSHO".to_vec(),
            },
        ]),
    };
    let client = EgovFilingClient::new(&transport, EgovApiConfig::default());

    // 1. Fetch skeleton XML
    let fetched_skeleton = client
        .fetch_skeleton_xml("tok", "4950086801020000")
        .expect("fetch skeleton");

    // 2. Parse schema + overlay XSD
    let mut schema = DynamicFormSchema::from_skeleton_xml(&fetched_skeleton).unwrap();
    schema.apply_xsd_bytes(xsd_bytes.as_bytes()).unwrap();

    // 3. Bind VC claims + user override
    let mut vc_claims = BTreeMap::new();
    vc_claims.insert("family_name".into(), "空音".into());
    vc_claims.insert("given_name".into(), "太郎".into());
    vc_claims.insert("my_number".into(), "123456789012".into());
    vc_claims.insert("birth_date".into(), "1990-05-01".into());
    vc_claims.insert("establishment_number".into(), "1301-123456-7".into());

    let mut values = schema.bind_vc_claims(&vc_claims);
    values.insert("/雇用保険資格取得届/被保険者/取得区分".into(), "1".into());

    // 4. Validate + render Markdown summary
    let issues = schema.validate_values(&values);
    assert!(issues.is_empty(), "expected 0 validation issues, got {issues:?}");
    let md = schema.to_markdown_summary(&values);
    assert!(md.contains("空音 太郎"));

    // 5. Fill skeleton XML
    let filled_xml = fill_skeleton_xml(&fetched_skeleton, &values).unwrap();
    let filled_str = String::from_utf8(filled_xml.clone()).unwrap();
    assert!(filled_str.contains("<元号>4</元号>"));
    assert!(filled_str.contains("<年>02</年>"));

    // 6. Package + sign with pure-Rust XML-DSig + verify with ibis_ooxml
    let key = rsa::RsaPrivateKey::from_pkcs8_der(TEST_KEY_DER).unwrap();
    let signer = SyntheticSigner(key);
    let manifest = PackageManifest {
        procedure_id: "4950086801020000".into(),
        procedure_name: "雇用保険被保険者資格取得届".into(),
        applicant_name: Some("空音 太郎".into()),
        signature_mode: SignatureMode::Standard,
        forms: vec![FormEntry {
            file_name: "forms/4950086801020000.xml".into(),
            form_id: "F001".into(),
            xml_bytes: filled_xml,
        }],
        attachments: vec![AttachmentEntry {
            file_name: "attachments/id.pdf".into(),
            mime_type: "application/pdf".into(),
            description: "本人確認書類".into(),
            bytes: b"%PDF-1.4\n".to_vec(),
        }],
    };
    let built = manifest
        .build_package("egov_e2e_001", Some(&signer))
        .expect("build signed package");
    let checks = verify_standalone_xml_signatures(&built.manifest_xml);
    assert_eq!(checks.len(), 1);
    assert_eq!(checks[0].signature_check, Check::Match);
    assert_eq!(checks[0].reference_checks[0].1, Check::Match);

    let archive = Archive::new(Arc::from(built.zip_bytes.clone())).unwrap();
    assert_eq!(archive.entries().len(), 3);

    // 7. Submit ZIP, poll status, download official document
    let receipt = client
        .submit_application_zip("tok", &built.zip_file_name, &built.zip_bytes)
        .expect("submit");
    assert_eq!(receipt.arrive_id, "202612119999");

    let status = client
        .get_application_status("tok", &receipt.arrive_id)
        .expect("status");
    assert_eq!(status.status, "手続終了");

    let official = client
        .download_official_documents("tok", &receipt.arrive_id)
        .expect("official doc");
    assert!(official.starts_with(b"PK\x03\x04"));
}
