// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use crate::jpki_card::{CardTransport, read_jpki_sign_certificates, sign_with_jpki_sign_key};
use x509_cert::der::Decode;
use zeroize::Zeroizing;

pub(crate) const MAX_SIGNING_PDF_BYTES: usize = 64 * 1024 * 1024;
const SHA256_DIGEST_INFO: &[u8] = &[
    0x30, 0x31, 0x30, 0x0D, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x01, 0x05,
    0x00, 0x04, 0x20,
];

fn signer_name(certificate: &x509_cert::Certificate) -> Result<String, String> {
    use x509_cert::der::asn1::{BmpString, ObjectIdentifier};
    use x509_cert::der::{Tag, Tagged};

    use x509_cert::der::asn1::Any;
    use x509_cert::ext::pkix::{SubjectAltName, name::GeneralName};

    const COMMON_NAME: ObjectIdentifier = ObjectIdentifier::new_unwrap("2.5.4.3");
    let subject = &certificate.tbs_certificate;
    let alternate = subject.get::<SubjectAltName>().map_err(|error| {
        format!("Could not read alternative names from the signature certificate ({error})")
    })?;
    let mut alternate_names = Vec::new();
    if let Some((_, names)) = &alternate {
        for name in &names.0 {
            match name {
                GeneralName::DirectoryName(directory) => {
                    alternate_names.extend(
                        directory
                            .0
                            .iter()
                            .flat_map(|rdn| rdn.0.iter())
                            .filter(|attribute| attribute.oid == COMMON_NAME)
                            .map(|attribute| &attribute.value),
                    );
                }
                GeneralName::OtherName(other) if other.type_id == COMMON_NAME => {
                    alternate_names.push(&other.value);
                }
                _ => {}
            }
        }
    }
    let candidates: Vec<&Any> = if alternate_names.is_empty() {
        subject
            .subject
            .0
            .iter()
            .flat_map(|rdn| rdn.0.iter())
            .filter(|attribute| attribute.oid == COMMON_NAME)
            .map(|attribute| &attribute.value)
            .collect()
    } else {
        alternate_names
    };
    let [name] = candidates.as_slice() else {
        return Err("The signature certificate must identify one signer name".into());
    };
    let name = match name.tag() {
        Tag::Utf8String | Tag::PrintableString => std::str::from_utf8(name.value())
            .map(str::to_owned)
            .map_err(|error| error.to_string())?,
        Tag::BmpString => name
            .decode_as::<BmpString>()
            .map_err(|error| error.to_string())?
            .chars()
            .collect(),
        _ => return Err("Unsupported name encoding in signature certificate".into()),
    };
    if name.trim().is_empty() || name.chars().any(char::is_control) {
        return Err("Invalid common name in signature certificate".into());
    }
    Ok(name)
}

#[derive(Clone)]
pub(crate) struct JpkiDocumentSigner {
    pub(crate) name: String,
    certificate: Vec<u8>,
    issuer: Option<Vec<u8>>,
}

impl JpkiDocumentSigner {
    pub(crate) fn read(card: &mut dyn CardTransport) -> Result<Self, String> {
        let (certificate, issuer) = read_jpki_sign_certificates(card)?;
        let decoded = x509_cert::Certificate::from_der(&certificate)
            .map_err(|error| format!("Could not read the signature certificate ({error})"))?;
        let seconds = time::OffsetDateTime::now_utc().unix_timestamp();
        let validity = &decoded.tbs_certificate.validity;
        if seconds < validity.not_before.to_unix_duration().as_secs() as i64
            || seconds > validity.not_after.to_unix_duration().as_secs() as i64
        {
            return Err("The signature certificate is outside its validity period".into());
        }
        let preflight = ibis_formats::xml_signature::check_certificate_signing_preflight(
            &certificate,
            &[],
            ibis_formats::xml_signature::CertificatePreflightTarget::DocumentSigning,
            seconds.max(1) as u64,
            Some("RS256"),
            Some("SHA-256"),
            None,
        )
        .map_err(|e| format!("Certificate signing preflight failed: {e}"))?;
        if !preflight.ready {
            return Err(format!(
                "The signature certificate is not eligible for signing: {}",
                preflight.errors.join("; ")
            ));
        }
        let name = signer_name(&decoded)?;
        Ok(Self {
            name,
            certificate,
            issuer,
        })
    }

    pub(crate) fn certificate(&self) -> &[u8] {
        &self.certificate
    }

    pub(crate) fn sign_digest(
        &self,
        card: &mut dyn CardTransport,
        digest: [u8; 32],
        pin: &str,
    ) -> ibis_pdf::Result<Vec<u8>> {
        if !valid_signature_pin(pin) {
            return Err(ibis_pdf::Error::new(
                "JPKI signature PIN must be 6–16 uppercase letters or digits",
            ));
        }
        let current = Self::read(card).map_err(ibis_pdf::Error::new)?;
        if current.certificate != self.certificate {
            return Err(ibis_pdf::Error::new(
                "The card certificate changed before signing",
            ));
        }
        let mut digest_info = Vec::with_capacity(SHA256_DIGEST_INFO.len() + digest.len());
        digest_info.extend_from_slice(SHA256_DIGEST_INFO);
        digest_info.extend_from_slice(&digest);
        let (signature, actual_cert, _) =
            sign_with_jpki_sign_key(card, pin, &digest_info).map_err(ibis_pdf::Error::new)?;
        if actual_cert != self.certificate {
            return Err(ibis_pdf::Error::new(
                "The card certificate changed during signing",
            ));
        }
        Ok(signature)
    }

    pub(crate) fn sign_cms(
        &self,
        card: &mut dyn CardTransport,
        document_digest: [u8; 32],
        pin: &str,
    ) -> ibis_pdf::Result<Vec<u8>> {
        ibis_pdf::signing::create_rsa_sha256(
            document_digest,
            &self.certificate,
            self.issuer.as_deref(),
            |digest| self.sign_digest(card, digest, pin),
        )
    }

    pub(crate) fn sign_pdf(
        &self,
        pdf: Vec<u8>,
        card: &mut dyn CardTransport,
        confirm: impl FnOnce() -> Result<Zeroizing<String>, String>,
    ) -> Result<Vec<u8>, String> {
        let now = time::OffsetDateTime::now_utc();
        let pdf_date = format!(
            "D:{:04}{:02}{:02}{:02}{:02}{:02}Z",
            now.year(),
            u8::from(now.month()),
            now.day(),
            now.hour(),
            now.minute(),
            now.second(),
        );
        ibis_pdf::signing::cosign_detached(pdf, &self.name, &pdf_date, |document_digest| {
            let pin = confirm().map_err(ibis_pdf::Error::new)?;
            self.sign_cms(card, document_digest, &pin)
        })
        .map_err(|error| error.to_string())
    }
}

pub(crate) fn valid_signature_pin(pin: &str) -> bool {
    (6..=16).contains(&pin.len())
        && pin
            .bytes()
            .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::signer_name;

    #[test]
    fn signing_uses_the_jpki_alternative_name_before_the_subject_identifier() {
        use x509_cert::der::Decode;
        use x509_cert::ext::AsExtension;
        use x509_cert::ext::pkix::{SubjectAltName, name::GeneralName};
        use x509_cert::name::Name;

        let mut cert = x509_cert::Certificate::from_der(include_bytes!(
            "../../ibis-pdf/tests/fixtures/signatures/synthetic-signing-cert.der"
        ))
        .unwrap();
        assert_eq!(signer_name(&cert).unwrap(), "Synthetic Test Signer");
        let alternate: Name = "CN=試験署名者".parse().unwrap();
        let san = SubjectAltName(vec![GeneralName::DirectoryName(alternate)]);
        let extension = san
            .to_extension(&cert.tbs_certificate.subject, &[])
            .unwrap();
        cert.tbs_certificate
            .extensions
            .get_or_insert_with(Vec::new)
            .push(extension);
        assert_eq!(signer_name(&cert).unwrap(), "試験署名者");
    }
}
