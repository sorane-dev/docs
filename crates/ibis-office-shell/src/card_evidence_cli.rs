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
use std::io::Read;
use std::path::{Path, PathBuf};
use zeroize::Zeroizing;

const HELP: &str = "sorane-card readers
sorane-card scan SCAN.json EVIDENCE.sorid
sorane-card claims EVIDENCE.sorid
sorane-card present EVIDENCE.sorid REQUEST.json VP.json
sorane-card sign-pdf INPUT.pdf SIGNED.pdf [READER]
sorane-card append-dss INPUT.pdf OUTPUT.pdf CERT.der [--crl CRL.der ...] [--ocsp OCSP.der ...]
sorane-card egov-pack MANIFEST.json OUTPUT.zip [--sign [READER]]
sorane-card egov-submit PACKAGE.zip [--base-url URL] [--token-env VAR]
sorane-card egov-status ARRIVE_ID [--base-url URL] [--token-env VAR]
sorane-card egov-procedures [KEYWORD]
sorane-card etax-deduction CERT.xml [CERT2.xml ...]
sorane-card etax-build MANIFEST.json OUTPUT.xtx [--sign [READER]]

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

pub(crate) use crate::save::write_new;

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

fn sign_pdf(input: &Path, output: &Path, reader: Option<&str>) -> Result<(), String> {
    use crate::jpki_document_signing::{JpkiDocumentSigner, MAX_SIGNING_PDF_BYTES};
    use sha2::{Digest, Sha256};

    let pdf = read(input, MAX_SIGNING_PDF_BYTES)?;
    if output.symlink_metadata().is_ok() {
        return Err("The signature output already exists".into());
    }
    let mut card = PcscCardTransport::connect(reader)?;
    let signer = JpkiDocumentSigner::read(&mut card)?;
    let hash = format!("{:x}", Sha256::digest(&pdf));
    let signed = signer.sign_pdf(pdf, &mut card, || {
        eprintln!(
            "Sign the reviewed PDF {:?} as {:?}. Source SHA-256 {hash}",
            input, signer.name
        );
        if secret("Type YES to confirm this PDF and signer: ")?.as_str() != "YES" {
            return Err("Signing was cancelled".into());
        }
        secret("JPKI signature PIN: ")
    })?;
    write_new(output, &signed)
}

fn append_dss(args: &[std::ffi::OsString]) -> Result<(), String> {
    use crate::jpki_document_signing::MAX_SIGNING_PDF_BYTES;
    const MAX_ARTIFACT_BYTES: usize = 4 * 1024 * 1024;

    if args.len() < 3 {
        return Err(HELP.into());
    }
    let input = Path::new(&args[0]);
    let output = Path::new(&args[1]);
    if output.symlink_metadata().is_ok() {
        return Err("The DSS output already exists".into());
    }
    let pdf = read(input, MAX_SIGNING_PDF_BYTES)?;

    let mut certs: Vec<Vec<u8>> = Vec::new();
    let mut crls: Vec<Vec<u8>> = Vec::new();
    let mut ocsps: Vec<Vec<u8>> = Vec::new();
    let mut i = 2usize;
    while i < args.len() {
        match args[i].to_str() {
            Some("--crl") => {
                let p = args.get(i + 1).ok_or("--crl requires a path")?;
                crls.push(read(Path::new(p), MAX_ARTIFACT_BYTES)?);
                i += 2;
            }
            Some("--ocsp") => {
                let p = args.get(i + 1).ok_or("--ocsp requires a path")?;
                ocsps.push(read(Path::new(p), MAX_ARTIFACT_BYTES)?);
                i += 2;
            }
            _ => {
                certs.push(read(Path::new(&args[i]), MAX_ARTIFACT_BYTES)?);
                i += 1;
            }
        }
    }

    let cert_refs: Vec<&[u8]> = certs.iter().map(Vec::as_slice).collect();
    let crl_refs: Vec<&[u8]> = crls.iter().map(Vec::as_slice).collect();
    let ocsp_refs: Vec<&[u8]> = ocsps.iter().map(Vec::as_slice).collect();
    let updated = ibis_pdf::signing::append_dss_incremental(
        pdf,
        &cert_refs,
        &crl_refs,
        &ocsp_refs,
    )
    .map_err(|e| e.to_string())?;
    write_new(output, &updated)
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
        (Some("append-dss"), rest) => append_dss(rest)?,
        (Some("egov-pack"), rest) => {
            crate::egov_filing_cli::egov_pack(rest, read, write_new, secret)?
        }
        (Some("egov-submit"), rest) => {
            crate::egov_filing_cli::egov_submit(rest, read, secret)?
        }
        (Some("egov-status"), rest) => crate::egov_filing_cli::egov_status(rest, secret)?,
        (Some("egov-procedures"), rest) => crate::egov_filing_cli::egov_procedures(rest)?,
        (Some("etax-deduction"), rest) => crate::egov_filing_cli::etax_deduction(rest, read)?,
        (Some("etax-build"), rest) => {
            crate::egov_filing_cli::etax_build(rest, read, write_new, secret)?
        }
        _ => return Err(HELP.into()),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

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
