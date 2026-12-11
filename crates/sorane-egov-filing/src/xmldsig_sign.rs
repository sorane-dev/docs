use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use sha2::{Digest, Sha256};
use ua_cryptography_xml_c14n::{Algorithm, DocumentText, canonicalize};

use crate::error::FilingError;

const DS_NS: &str = "http://www.w3.org/2000/09/xmldsig#";
const C14N_ALG: &str = "http://www.w3.org/TR/2001/REC-xml-c14n-20010315";
const ENVELOPED_TRANSFORM: &str = "http://www.w3.org/2000/09/xmldsig#enveloped-signature";
const RSA_SHA256_ALG: &str = "http://www.w3.org/2001/04/xmldsig-more#rsa-sha256";
const SHA256_ALG: &str = "http://www.w3.org/2001/04/xmlenc#sha256";

/// Abstract XML-DSig signer (implemented by JPKI card, PKCS#11, or software keys).
pub trait XmlSigner {
    /// Sign the canonicalized `<SignedInfo>` bytes using RSA PKCS#1 v1.5 with SHA-256.
    fn sign_rsa_sha256(&self, signed_info_c14n: &[u8]) -> Result<Vec<u8>, FilingError>;

    /// DER-encoded X.509 signing certificate.
    fn certificate_der(&self) -> &[u8];
}

/// Sign an XML document by inserting `<Signature xmlns="http://www.w3.org/2000/09/xmldsig#">`
/// immediately before the root element's closing tag.
///
/// - When `target_id` is `Some(id)`, the `<Reference>` targets `#<id>` (e.g. `<構成情報 Id="KouseiInfo">`)
///   using Inclusive C14N, which is also verifiable end-to-end by
///   `ibis_ooxml::signature::verify_standalone_xml_signatures`.
/// - When `target_id` is `None`, the `<Reference>` uses `URI=""` with `enveloped-signature` + C14N.
pub fn sign_enveloped_xml_sha256(
    xml: &[u8],
    signer: &dyn XmlSigner,
    signature_id: Option<&str>,
) -> Result<Vec<u8>, FilingError> {
    sign_xml_sha256_with_target(xml, None, signer, signature_id)
}

/// Sign a specific element by `Id` attribute (or the whole document if `target_id` is `None`).
pub fn sign_xml_sha256_with_target(
    xml: &[u8],
    target_id: Option<&str>,
    signer: &dyn XmlSigner,
    signature_id: Option<&str>,
) -> Result<Vec<u8>, FilingError> {
    let xml_str = std::str::from_utf8(xml.strip_prefix(b"\xef\xbb\xbf").unwrap_or(xml))
        .map_err(|e| FilingError::Xml(format!("XML is not valid UTF-8: {e}")))?;

    let doc_text = DocumentText::decode(xml_str.as_bytes())
        .map_err(|e| FilingError::Xml(format!("failed to decode XML for canonicalization: {e}")))?;
    let doc = doc_text
        .parse()
        .map_err(|e| FilingError::Xml(format!("failed to parse XML for canonicalization: {e}")))?;
    let root = doc.root_element();

    let (target_node, ref_uri, transforms_xml) = match target_id {
        Some(id) => {
            let found = doc
                .descendants()
                .find(|n| {
                    n.is_element()
                        && (n.attribute("Id") == Some(id) || n.attribute("id") == Some(id))
                })
                .ok_or_else(|| FilingError::Xml(format!("target element Id=\"{id}\" not found")))?;
            (
                found,
                format!("#{id}"),
                format!("<Transforms><Transform Algorithm=\"{C14N_ALG}\"/></Transforms>"),
            )
        }
        None => (
            root,
            String::new(),
            format!(
                "<Transforms><Transform Algorithm=\"{ENVELOPED_TRANSFORM}\"/><Transform Algorithm=\"{C14N_ALG}\"/></Transforms>"
            ),
        ),
    };

    let target_c14n = canonicalize(target_node, Algorithm::Inclusive, &[], None);
    let digest = Sha256::digest(&target_c14n);
    let digest_b64 = BASE64.encode(digest);

    let signed_info_xml = format!(
        concat!(
            "<SignedInfo xmlns=\"{ds}\">",
            "<CanonicalizationMethod Algorithm=\"{c14n}\"/>",
            "<SignatureMethod Algorithm=\"{sig_alg}\"/>",
            "<Reference URI=\"{ref_uri}\">",
            "{transforms}",
            "<DigestMethod Algorithm=\"{dig_alg}\"/>",
            "<DigestValue>{digest}</DigestValue>",
            "</Reference>",
            "</SignedInfo>"
        ),
        ds = DS_NS,
        c14n = C14N_ALG,
        sig_alg = RSA_SHA256_ALG,
        ref_uri = escape_xml_attr(&ref_uri),
        transforms = transforms_xml,
        dig_alg = SHA256_ALG,
        digest = digest_b64,
    );

    let signed_info_doc_text = DocumentText::decode(signed_info_xml.as_bytes())
        .map_err(|e| FilingError::Xml(format!("failed to decode SignedInfo: {e}")))?;
    let signed_info_doc = signed_info_doc_text
        .parse()
        .map_err(|e| FilingError::Xml(format!("failed to parse SignedInfo: {e}")))?;
    let signed_info_c14n = canonicalize(
        signed_info_doc.root_element(),
        Algorithm::Inclusive,
        &[],
        None,
    );

    let sig_bytes = signer.sign_rsa_sha256(&signed_info_c14n)?;
    let sig_b64 = BASE64.encode(sig_bytes);
    let cert_b64 = BASE64.encode(signer.certificate_der());

    let signed_info_inner = format!(
        concat!(
            "<SignedInfo>",
            "<CanonicalizationMethod Algorithm=\"{c14n}\"/>",
            "<SignatureMethod Algorithm=\"{sig_alg}\"/>",
            "<Reference URI=\"{ref_uri}\">",
            "{transforms}",
            "<DigestMethod Algorithm=\"{dig_alg}\"/>",
            "<DigestValue>{digest}</DigestValue>",
            "</Reference>",
            "</SignedInfo>"
        ),
        c14n = C14N_ALG,
        sig_alg = RSA_SHA256_ALG,
        ref_uri = escape_xml_attr(&ref_uri),
        transforms = transforms_xml,
        dig_alg = SHA256_ALG,
        digest = digest_b64,
    );

    let id_attr = match signature_id {
        Some(id) if !id.trim().is_empty() => format!(" Id=\"{}\"", escape_xml_attr(id.trim())),
        _ => String::new(),
    };

    let signature_block = format!(
        "<Signature xmlns=\"{ds}\"{id_attr}>{signed_info}<SignatureValue>{sig}</SignatureValue><KeyInfo><X509Data><X509Certificate>{cert}</X509Certificate></X509Data></KeyInfo></Signature>",
        ds = DS_NS,
        id_attr = id_attr,
        signed_info = signed_info_inner,
        sig = sig_b64,
        cert = cert_b64,
    );

    let close_pos = xml_str
        .rfind("</")
        .ok_or_else(|| FilingError::Xml("XML root element has no closing tag".to_string()))?;

    let mut out = String::with_capacity(xml_str.len() + signature_block.len());
    out.push_str(&xml_str[..close_pos]);
    out.push_str(&signature_block);
    out.push_str(&xml_str[close_pos..]);
    Ok(out.into_bytes())
}

fn escape_xml_attr(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use ibis_ooxml::signature::{Check, verify_standalone_xml_signatures};
    use rsa::Pkcs1v15Sign;
    use rsa::pkcs8::DecodePrivateKey;
    use sha2::Sha256;

    const TEST_KEY_DER: &[u8] =
        include_bytes!("../../ibis-pdf/tests/fixtures/signatures/synthetic-signing-key.der");
    const TEST_CERT_DER: &[u8] =
        include_bytes!("../../ibis-pdf/tests/fixtures/signatures/synthetic-signing-cert.der");

    struct TestRsaSigner {
        key: rsa::RsaPrivateKey,
        cert_der: Vec<u8>,
    }

    impl TestRsaSigner {
        fn new() -> Self {
            let key = rsa::RsaPrivateKey::from_pkcs8_der(TEST_KEY_DER).expect("valid synthetic key");
            Self {
                key,
                cert_der: TEST_CERT_DER.to_vec(),
            }
        }
    }

    impl XmlSigner for TestRsaSigner {
        fn sign_rsa_sha256(&self, signed_info_c14n: &[u8]) -> Result<Vec<u8>, FilingError> {
            let digest = Sha256::digest(signed_info_c14n);
            self.key
                .sign(Pkcs1v15Sign::new::<Sha256>(), &digest)
                .map_err(|e| FilingError::Signing(e.to_string()))
        }

        fn certificate_der(&self) -> &[u8] {
            &self.cert_der
        }
    }

    #[test]
    fn roundtrip_id_targeted_xmldsig_verifies_with_ibis_ooxml() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<DataRoot>
  <構成情報 Id="KouseiInfo">
    <手続ID>4950086801020000</手続ID>
    <手続名>雇用保険被保険者資格取得届</手続名>
  </構成情報>
</DataRoot>"#
            .as_bytes();

        let signer = TestRsaSigner::new();
        let signed = sign_xml_sha256_with_target(xml, Some("KouseiInfo"), &signer, Some("Sig1"))
            .expect("signing succeeds");

        let checks = verify_standalone_xml_signatures(&signed);
        assert_eq!(checks.len(), 1, "expected 1 signature");
        assert_eq!(checks[0].id.as_deref(), Some("Sig1"));
        assert_eq!(checks[0].signature_check, Check::Match);
        assert_eq!(checks[0].reference_checks.len(), 1);
        assert_eq!(checks[0].reference_checks[0].1, Check::Match);
    }

    #[test]
    fn tampered_xml_fails_digest_check() {
        let xml = b"<DataRoot><Target Id=\"T1\">100</Target></DataRoot>";
        let signer = TestRsaSigner::new();
        let signed =
            sign_xml_sha256_with_target(xml, Some("T1"), &signer, None).expect("signing succeeds");
        let signed_str = String::from_utf8(signed).unwrap().replace("100", "200");

        let checks = verify_standalone_xml_signatures(signed_str.as_bytes());
        assert_eq!(checks.len(), 1);
        assert_ne!(checks[0].reference_checks[0].1, Check::Match);
    }
}
