// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use crate::card_evidence::{
    self, CardInput, Issuer, MAX_EVIDENCE_BYTES, PresentationFormat, PresentationRequest,
};
use crate::jpki_card::pcsc_native::PcscCardTransport;
use serde::Deserialize;
use std::collections::BTreeSet;
use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use zeroize::Zeroizing;

const HELP: &str = "sorane-card readers
sorane-card scan SCAN.json EVIDENCE.sorid
sorane-card claims EVIDENCE.sorid
sorane-card present EVIDENCE.sorid REQUEST.json VP.json
sorane-card sign-pdf INPUT.pdf SIGNED.pdf [READER]

Card PINs, passport MRZ fields and evidence passphrases are prompted privately.
The presentation command writes a vp_token JSON value for the named verifier.
See docs/mynumber-identity-vc.md for the input file formats.";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Scan {
    card: Card,
    reader: Option<String>,
    issuer: String,
    issuer_jwk: PathBuf,
    signer_chain: Vec<PathBuf>,
    // Older scan configurations opted in by supplying this field.
    number_purpose: Option<String>,
    #[serde(default)]
    retain_number: bool,
    #[serde(default)]
    photo_with_number: bool,
    #[serde(default)]
    read_surface: bool,
    #[serde(default)]
    use_license_pin2: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Card {
    MyNumber,
    DriverLicense,
    Passport,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Request {
    format: Format,
    credential_id: String,
    pub(crate) client_id: String,
    nonce: String,
    pub(crate) response_uri: String,
    pub(crate) claims: BTreeSet<String>,
    pub(crate) number_purpose: Option<String>,
}

impl Request {
    pub(crate) fn load(path: &Path) -> Result<Self, String> {
        config(path)
    }

    pub(crate) fn presentation(&self) -> PresentationRequest<'_> {
        PresentationRequest {
            format: match self.format {
                Format::SdJwt => PresentationFormat::SdJwt,
                Format::Mdoc => PresentationFormat::Mdoc,
            },
            credential_id: &self.credential_id,
            client_id: &self.client_id,
            nonce: &self.nonce,
            response_uri: &self.response_uri,
            claims: &self.claims,
            number_purpose: self.number_purpose.as_deref(),
        }
    }

    pub(crate) fn validate_sensitive_recipient(&self) -> Result<(), String> {
        if !self.claims.contains("my_number") {
            return Ok(());
        }
        let path = crate::app_data::base()
            .ok_or_else(|| crate::i18n::text("card-presentation.untrusted").to_string())?
            .join("ibisOffice/card-evidence/trusted-verifiers.json");
        self.validate_trusted_recipient(&path)
    }

    fn validate_trusted_recipient(&self, path: &Path) -> Result<(), String> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct TrustedVerifier {
            client_id: String,
            response_uri: String,
        }

        let untrusted = || crate::i18n::text("card-presentation.untrusted").to_string();
        let verifiers: Vec<TrustedVerifier> = config(path).map_err(|_| untrusted())?;
        if !verifiers.iter().any(|entry| {
            entry.client_id == self.client_id && entry.response_uri == self.response_uri
        }) {
            return Err(untrusted());
        }
        Ok(())
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn format_name(&self) -> &'static str {
        match self.format {
            Format::SdJwt => "SD-JWT",
            Format::Mdoc => "mdoc",
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Format {
    SdJwt,
    Mdoc,
}

fn read(path: &Path, limit: usize) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    File::open(path)
        .and_then(|file| file.take((limit + 1) as u64).read_to_end(&mut bytes))
        .map_err(|error| format!("Could not read {} ({error})", path.display()))?;
    if bytes.len() > limit {
        return Err(format!("{} exceeds the file size limit", path.display()));
    }
    Ok(bytes)
}

fn config<T: for<'a> Deserialize<'a>>(path: &Path) -> Result<T, String> {
    serde_json::from_slice(&read(path, 65536)?).map_err(|error| {
        format!(
            "Invalid JSON in {} at line {}, column {}",
            path.display(),
            error.line(),
            error.column()
        )
    })
}

fn secret(prompt: &str) -> Result<Zeroizing<String>, String> {
    rpassword::prompt_password(prompt)
        .map(Zeroizing::new)
        .map_err(|_| "Could not read the private terminal input".into())
}

pub(crate) fn write_new(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let dir = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut file = tempfile::NamedTempFile::new_in(dir).map_err(|error| error.to_string())?;
    file.write_all(bytes)
        .and_then(|()| file.as_file().sync_all())
        .map_err(|error| error.to_string())?;
    file.persist_noclobber(path)
        .map_err(|error| format!("Could not save {} ({})", path.display(), error.error))?;
    Ok(())
}

fn load_issuer(
    config_path: &Path,
    id: &str,
    key: &Path,
    chain: &[PathBuf],
) -> Result<Issuer, String> {
    let dir = config_path.parent().unwrap_or(Path::new("."));
    let jwk = Zeroizing::new(read(&dir.join(key), 16384)?);
    let chain = chain
        .iter()
        .map(|path| read(&dir.join(path), 65536))
        .collect::<Result<_, _>>()?;
    Issuer::new(
        id,
        std::str::from_utf8(&jwk).map_err(|_| "Invalid JWK encoding")?,
        chain,
    )
}

#[cfg(target_os = "macos")]
pub(crate) fn load_issuer_for_app(path: &Path) -> Result<(Issuer, Option<String>), String> {
    #[derive(Deserialize)]
    struct IssuerConfig {
        issuer: String,
        issuer_jwk: PathBuf,
        signer_chain: Vec<PathBuf>,
        reader: Option<String>,
    }
    let settings: IssuerConfig = config(path)?;
    let issuer = load_issuer(
        path,
        &settings.issuer,
        &settings.issuer_jwk,
        &settings.signer_chain,
    )?;
    Ok((issuer, settings.reader))
}

fn scan(config_path: &Path, output: &Path) -> Result<(), String> {
    let config: Scan = config(config_path)?;
    let retain_number = config.retain_number || config.number_purpose.is_some();
    if (!matches!(config.card, Card::MyNumber)
        && (retain_number || config.read_surface || config.photo_with_number))
        || (config.photo_with_number && !config.read_surface)
        || (!matches!(config.card, Card::DriverLicense) && config.use_license_pin2)
    {
        return Err("Card options do not match the selected card".into());
    }
    if output.exists() {
        return Err("The evidence output file already exists".into());
    }
    let issuer = load_issuer(
        config_path,
        &config.issuer,
        &config.issuer_jwk,
        &config.signer_chain,
    )?;
    let passphrase = secret("New evidence passphrase: ")?;
    if secret("Confirm evidence passphrase: ")?.as_str() != passphrase.as_str() {
        return Err("The evidence passphrases differ".into());
    }
    let mut reader = PcscCardTransport::connect(config.reader.as_deref())?;
    let evidence = match config.card {
        Card::MyNumber => {
            use crate::jpki_card::MyNumberPortrait;
            if retain_number || config.photo_with_number {
                let notice = if retain_number {
                    "Capture and save My Number in the encrypted evidence."
                } else {
                    "Use My Number locally to read the portrait and discard it afterwards."
                };
                eprintln!("{notice}");
                if secret("Type YES to confirm: ")?.as_str() != "YES" {
                    return Err("Number capture was cancelled".into());
                }
            }
            let pin = secret("My Number Card input-assistance PIN: ")?;
            let surface_code_b =
                (config.read_surface && !retain_number && !config.photo_with_number)
                    .then(|| secret("Card front verification code B (14 digits): "))
                    .transpose()?;
            let portrait = if let Some(code) = surface_code_b.as_ref() {
                MyNumberPortrait::CodeB(code)
            } else if config.read_surface {
                MyNumberPortrait::UseMyNumber
            } else {
                MyNumberPortrait::None
            };
            card_evidence::capture(
                &mut reader,
                CardInput::MyNumber {
                    pin: &pin,
                    retain_number,
                    portrait,
                },
                &issuer,
                &passphrase,
            )?
        }
        Card::DriverLicense => {
            let pin1 = secret("Driving licence PIN 1: ")?;
            let pin2 = config
                .use_license_pin2
                .then(|| secret("Driving licence PIN 2: "))
                .transpose()?;
            card_evidence::capture(
                &mut reader,
                CardInput::DriverLicense {
                    pin1: &pin1,
                    pin2: pin2.as_ref().map(|pin| pin.as_str()),
                },
                &issuer,
                &passphrase,
            )?
        }
        Card::Passport => {
            let number = secret("Passport document number as printed in the MRZ: ")?;
            let birth = secret("Passport birth date (YYMMDD): ")?;
            let expiry = secret("Passport expiry date (YYMMDD): ")?;
            card_evidence::capture(
                &mut reader,
                CardInput::Passport {
                    number: &number,
                    birth: &birth,
                    expiry: &expiry,
                },
                &issuer,
                &passphrase,
            )?
        }
    };
    drop(reader);
    write_new(output, &evidence)
}

fn present(evidence_path: &Path, request_path: &Path, output: &Path) -> Result<(), String> {
    let request = Request::load(request_path)?;
    request.presentation().validate_number_purpose()?;
    request.validate_sensitive_recipient()?;
    eprintln!(
        "Create a presentation for {:?} at {:?} with {:?}.",
        request.client_id, request.response_uri, request.claims
    );
    if request.claims.contains("my_number") {
        eprintln!(
            "The presentation contains My Number for statutory purpose {:?}.",
            request.number_purpose
        );
    }
    if secret("Type YES to confirm these disclosures and recipient: ")?.as_str() != "YES" {
        return Err("Presentation was cancelled".into());
    }
    let evidence = read(evidence_path, MAX_EVIDENCE_BYTES)?;
    let secret = secret("Evidence passphrase: ")?;
    let token = Zeroizing::new(card_evidence::present(
        &evidence,
        &secret,
        &request.presentation(),
    )?);
    write_new(output, token.as_bytes())
}

const MAX_SIGNING_PDF_BYTES: usize = 64 * 1024 * 1024;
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

fn sign_pdf(input: &Path, output: &Path, reader: Option<&str>) -> Result<(), String> {
    use crate::jpki_card::{read_jpki_sign_certificates, sign_with_jpki_sign_key};
    use sha2::{Digest, Sha256};
    use x509_cert::der::Decode;

    let pdf = read(input, MAX_SIGNING_PDF_BYTES)?;
    if output.symlink_metadata().is_ok() {
        return Err("The signature output already exists".into());
    }
    let mut card = PcscCardTransport::connect(reader)?;
    let (sign_cert, issuer) = read_jpki_sign_certificates(&mut card)?;
    let certificate = x509_cert::Certificate::from_der(&sign_cert)
        .map_err(|error| format!("Could not read the signature certificate ({error})"))?;
    let signer = signer_name(&certificate)?;
    let now = time::OffsetDateTime::now_utc();
    let seconds = now.unix_timestamp();
    let validity = &certificate.tbs_certificate.validity;
    if seconds < validity.not_before.to_unix_duration().as_secs() as i64
        || seconds > validity.not_after.to_unix_duration().as_secs() as i64
    {
        return Err("The signature certificate is outside its validity period".into());
    }
    let pdf_date = format!(
        "D:{:04}{:02}{:02}{:02}{:02}{:02}Z",
        now.year(),
        u8::from(now.month()),
        now.day(),
        now.hour(),
        now.minute(),
        now.second(),
    );
    let hash = format!("{:x}", Sha256::digest(&pdf));
    let signed = ibis_pdf::signing::sign_detached(pdf, &signer, &pdf_date, |document_digest| {
        eprintln!(
            "Sign the reviewed PDF {:?} as {signer:?}. Source SHA-256 {hash}",
            input
        );
        if secret("Type YES to confirm this PDF and signer: ")
            .map_err(ibis_pdf::Error::new)?
            .as_str()
            != "YES"
        {
            return Err(ibis_pdf::Error::new("Signing was cancelled"));
        }
        let pin = secret("JPKI signature PIN: ").map_err(ibis_pdf::Error::new)?;
        if !(6..=16).contains(&pin.len())
            || !pin
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
        {
            return Err(ibis_pdf::Error::new(
                "JPKI signature PIN must be 6-16 uppercase letters or digits",
            ));
        }
        ibis_pdf::signing::create_rsa_sha256(
            document_digest,
            &sign_cert,
            issuer.as_deref(),
            |digest| {
                let mut digest_info = SHA256_DIGEST_INFO.to_vec();
                digest_info.extend_from_slice(&digest);
                let (signature, actual_cert, _) =
                    sign_with_jpki_sign_key(&mut card, &pin, &digest_info)
                        .map_err(ibis_pdf::Error::new)?;
                if actual_cert != sign_cert {
                    return Err(ibis_pdf::Error::new(
                        "The card certificate changed before signing",
                    ));
                }
                Ok(signature)
            },
        )
    })
    .map_err(|error| error.to_string())?;
    write_new(output, &signed)
}

pub fn run(args: impl IntoIterator<Item = std::ffi::OsString>) -> Result<(), String> {
    let args: Vec<_> = args.into_iter().collect();
    let command = args.first().and_then(|s| s.to_str());
    match (command, &args[1.min(args.len())..]) {
        (None | Some("--help" | "-h"), []) => println!("{HELP}"),
        (Some("readers"), []) => {
            for reader in PcscCardTransport::list_readers()? {
                println!("{reader}");
            }
        }
        (Some("scan"), [config, output]) => scan(Path::new(config), Path::new(output))?,
        (Some("claims"), [evidence]) => {
            let blob = read(Path::new(evidence), MAX_EVIDENCE_BYTES)?;
            for claim in card_evidence::claim_names(&blob, &secret("Evidence passphrase: ")?)? {
                println!("{claim}");
            }
        }
        (Some("present"), [evidence, request, output]) => {
            present(Path::new(evidence), Path::new(request), Path::new(output))?
        }
        (Some("sign-pdf"), [input, output]) => sign_pdf(Path::new(input), Path::new(output), None)?,
        (Some("sign-pdf"), [input, output, reader]) => {
            let reader = reader.to_str().ok_or("Reader name must be UTF-8")?;
            sign_pdf(Path::new(input), Path::new(output), Some(reader))?;
        }
        _ => return Err(HELP.into()),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn card_number_verifier_requires_the_configured_id_and_exact_endpoint() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("trusted-verifiers.json");
        let mut request: Request = serde_json::from_value(serde_json::json!({
            "format": "sd_jwt",
            "credential_id": "identity",
            "client_id": "verifier.example",
            "nonce": "synthetic",
            "response_uri": "https://verifier.example/response",
            "claims": ["my_number"],
            "number_purpose": "synthetic purpose"
        }))
        .unwrap();
        assert!(request.validate_trusted_recipient(&path).is_err());
        std::fs::write(&path, br#"[{"client_id":"verifier.example","response_uri":"https://verifier.example/response"}]"#).unwrap();
        assert!(request.validate_trusted_recipient(&path).is_ok());
        request.response_uri = "https://verifier.example/other".into();
        assert!(request.validate_trusted_recipient(&path).is_err());
        request.response_uri = "https://verifier.example/response".into();
        request.client_id = "another-verifier.example".into();
        assert!(request.validate_trusted_recipient(&path).is_err());
    }
}
