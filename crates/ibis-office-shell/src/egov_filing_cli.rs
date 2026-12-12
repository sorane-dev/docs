// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use std::cell::RefCell;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use sha2::{Digest, Sha256};
use sorane_egov_filing::{
    AttachmentEntry, EgovApiConfig, EgovFilingClient, FilingError, FormEntry, PackageManifest,
    SignatureMode, XmlSigner,
};
use sorane_http::UreqTransport;
use zeroize::Zeroizing;

use crate::jpki_card::CardTransport;
use crate::jpki_card::pcsc_native::PcscCardTransport;
use crate::jpki_document_signing::JpkiDocumentSigner;

/// JPKI My Number Card adapter for [`XmlSigner`].
pub(crate) struct JpkiXmlSigner<'a> {
    signer: &'a JpkiDocumentSigner,
    card: RefCell<&'a mut dyn CardTransport>,
    pin: Zeroizing<String>,
}

impl<'a> JpkiXmlSigner<'a> {
    pub(crate) fn new(
        signer: &'a JpkiDocumentSigner,
        card: &'a mut dyn CardTransport,
        pin: Zeroizing<String>,
    ) -> Self {
        Self {
            signer,
            card: RefCell::new(card),
            pin,
        }
    }
}

impl XmlSigner for JpkiXmlSigner<'_> {
    fn sign_rsa_sha256(&self, signed_info_c14n: &[u8]) -> Result<Vec<u8>, FilingError> {
        let digest: [u8; 32] = Sha256::digest(signed_info_c14n).into();
        let mut card = self.card.borrow_mut();
        self.signer
            .sign_digest(*card, digest, &self.pin)
            .map_err(|e| FilingError::Signing(e.to_string()))
    }

    fn certificate_der(&self) -> &[u8] {
        self.signer.certificate()
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CliManifest {
    procedure_id: String,
    procedure_name: String,
    #[serde(default)]
    applicant_name: Option<String>,
    #[serde(default = "default_signature_mode")]
    signature_mode: String,
    #[serde(default)]
    package_base_name: Option<String>,
    forms: Vec<CliFormEntry>,
    #[serde(default)]
    attachments: Vec<CliAttachmentEntry>,
}

fn default_signature_mode() -> String {
    "standard".to_string()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CliFormEntry {
    file_name: String,
    form_id: String,
    xml_path: PathBuf,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CliAttachmentEntry {
    file_name: String,
    mime_type: String,
    description: String,
    path: PathBuf,
}

pub(crate) fn egov_pack(
    args: &[OsString],
    read_file: fn(&Path, usize) -> Result<Vec<u8>, String>,
    write_new: fn(&Path, &[u8]) -> Result<(), String>,
    prompt_secret: fn(&str) -> Result<Zeroizing<String>, String>,
) -> Result<(), String> {
    let [manifest_arg, output_arg, rest @ ..] = args else {
        return Err("Usage: sorane-card egov-pack MANIFEST.json OUTPUT.zip [--sign [READER]]".into());
    };
    let manifest_path = Path::new(manifest_arg);
    let output_path = Path::new(output_arg);
    if output_path.symlink_metadata().is_ok() {
        return Err(format!("Output already exists: {}", output_path.display()));
    }

    let (sign, reader_name) = match rest {
        [] => (false, None),
        [flag] if flag == "--sign" => (true, None),
        [flag, reader] if flag == "--sign" => {
            let r = reader.to_str().ok_or("Reader name must be UTF-8")?;
            (true, Some(r))
        }
        _ => {
            return Err(
                "Usage: sorane-card egov-pack MANIFEST.json OUTPUT.zip [--sign [READER]]".into(),
            );
        }
    };

    let manifest_bytes = read_file(manifest_path, 1024 * 1024)?;
    let cli: CliManifest = serde_json::from_slice(&manifest_bytes)
        .map_err(|e| format!("Invalid manifest JSON in {}: {e}", manifest_path.display()))?;
    let base_dir = manifest_path.parent().unwrap_or_else(|| Path::new("."));

    let signature_mode = match cli.signature_mode.as_str() {
        "standard" => SignatureMode::Standard,
        "individual" => SignatureMode::IndividualFile,
        other => return Err(format!("Unsupported signature_mode: {other}")),
    };

    let mut forms = Vec::with_capacity(cli.forms.len());
    for f in cli.forms {
        let p = resolve_rel(base_dir, &f.xml_path);
        let xml_bytes = read_file(&p, 32 * 1024 * 1024)?;
        forms.push(FormEntry {
            file_name: f.file_name,
            form_id: f.form_id,
            xml_bytes,
        });
    }

    let mut attachments = Vec::with_capacity(cli.attachments.len());
    for a in cli.attachments {
        let p = resolve_rel(base_dir, &a.path);
        let bytes = read_file(&p, 64 * 1024 * 1024)?;
        attachments.push(AttachmentEntry {
            file_name: a.file_name,
            mime_type: a.mime_type,
            description: a.description,
            bytes,
        });
    }

    let package_base_name = cli.package_base_name.unwrap_or_else(|| {
        output_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("egov_submission")
            .to_string()
    });

    let manifest = PackageManifest {
        procedure_id: cli.procedure_id,
        procedure_name: cli.procedure_name,
        applicant_name: cli.applicant_name,
        signature_mode,
        forms,
        attachments,
    };

    let built = if sign {
        let mut card = PcscCardTransport::connect(reader_name)?;
        let doc_signer = JpkiDocumentSigner::read(&mut card)?;
        eprintln!(
            "Sign e-Gov submission package for {} ({}) as {:?}.",
            manifest.procedure_name, manifest.procedure_id, doc_signer.name
        );
        if prompt_secret("Type YES to confirm e-Gov XML-DSig signing: ")?.as_str() != "YES" {
            return Err("Signing was cancelled".into());
        }
        let pin = prompt_secret("JPKI signature PIN: ")?;
        let xml_signer = JpkiXmlSigner::new(&doc_signer, &mut card, pin);
        manifest
            .build_package(&package_base_name, Some(&xml_signer))
            .map_err(|e| e.to_string())?
    } else {
        manifest
            .build_package(&package_base_name, None)
            .map_err(|e| e.to_string())?
    };

    write_new(output_path, &built.zip_bytes)?;
    println!(
        "{}",
        serde_json::json!({
            "zip_file": output_path.display().to_string(),
            "zip_bytes": built.zip_bytes.len(),
            "signed": sign,
        })
    );
    Ok(())
}

pub(crate) fn egov_submit(
    args: &[OsString],
    read_file: fn(&Path, usize) -> Result<Vec<u8>, String>,
    prompt_secret: fn(&str) -> Result<Zeroizing<String>, String>,
) -> Result<(), String> {
    let [zip_arg, rest @ ..] = args else {
        return Err(
            "Usage: sorane-card egov-submit PACKAGE.zip [--base-url URL] [--token-env VAR]".into(),
        );
    };
    let (base_url, token_env) = parse_api_flags(rest)?;
    let token = resolve_bearer_token(&token_env, prompt_secret)?;
    let zip_path = Path::new(zip_arg);
    let zip_bytes = read_file(zip_path, sorane_egov_filing::MAX_ZIP_BYTES)?;
    let file_name = zip_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("submission.zip");

    let transport = UreqTransport;
    let client = EgovFilingClient::new(
        &transport,
        EgovApiConfig {
            base_url,
            ..EgovApiConfig::default()
        },
    );
    let receipt = client
        .submit_application_zip(&token, file_name, &zip_bytes)
        .map_err(|e| e.to_string())?;
    println!(
        "{}",
        serde_json::to_string_pretty(&receipt).map_err(|e| e.to_string())?
    );
    Ok(())
}

pub(crate) fn egov_status(
    args: &[OsString],
    prompt_secret: fn(&str) -> Result<Zeroizing<String>, String>,
) -> Result<(), String> {
    let [arrive_arg, rest @ ..] = args else {
        return Err(
            "Usage: sorane-card egov-status ARRIVE_ID [--base-url URL] [--token-env VAR]".into(),
        );
    };
    let arrive_id = arrive_arg
        .to_str()
        .ok_or("ARRIVE_ID must be valid UTF-8")?;
    let (base_url, token_env) = parse_api_flags(rest)?;
    let token = resolve_bearer_token(&token_env, prompt_secret)?;

    let transport = UreqTransport;
    let client = EgovFilingClient::new(
        &transport,
        EgovApiConfig {
            base_url,
            ..EgovApiConfig::default()
        },
    );
    let status = client
        .get_application_status(&token, arrive_id)
        .map_err(|e| e.to_string())?;
    println!(
        "{}",
        serde_json::to_string_pretty(&status).map_err(|e| e.to_string())?
    );
    Ok(())
}

pub(crate) fn egov_procedures(args: &[OsString]) -> Result<(), String> {
    let keyword = match args {
        [] => None,
        [kw] => Some(kw.to_str().ok_or("keyword must be UTF-8")?),
        _ => return Err("Usage: sorane-card egov-procedures [KEYWORD]".into()),
    };
    let list = sorane_egov_filing::search_procedure_profiles(keyword, None);
    for p in list {
        println!("{}\t[{}]\t{}", p.proc_id, p.category, p.proc_name);
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CliEtaxManifest {
    #[serde(default = "default_tax_domain")]
    domain: String,
    header: sorane_etax::EtaxHeader,
    #[serde(default)]
    forms: Vec<CliEtaxForm>,
    #[serde(default)]
    drafts: Vec<sorane_etax::EtaxFormDraft>,
    #[serde(default)]
    auto_koa110_year: Option<u16>,
    #[serde(default)]
    certificate_paths: Vec<PathBuf>,
}

fn default_tax_domain() -> String {
    "shotoku".to_string()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CliEtaxForm {
    form_id: String,
    xml_path: PathBuf,
}

pub(crate) fn etax_deduction(
    args: &[OsString],
    read_file: fn(&Path, usize) -> Result<Vec<u8>, String>,
) -> Result<(), String> {
    if args.is_empty() {
        return Err("Usage: sorane-card etax-deduction CERT.xml [CERT2.xml ...]".into());
    }
    let mut buffers = Vec::with_capacity(args.len());
    for arg in args {
        buffers.push(read_file(Path::new(arg), 16 * 1024 * 1024)?);
    }
    let slices: Vec<&[u8]> = buffers.iter().map(Vec::as_slice).collect();
    let report = sorane_etax::inspect_etax_certificates(&slices).map_err(|e| e.to_string())?;
    println!(
        "{}",
        serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?
    );
    Ok(())
}

pub(crate) fn etax_build(
    args: &[OsString],
    read_file: fn(&Path, usize) -> Result<Vec<u8>, String>,
    write_new: fn(&Path, &[u8]) -> Result<(), String>,
    prompt_secret: fn(&str) -> Result<Zeroizing<String>, String>,
) -> Result<(), String> {
    let [manifest_arg, output_arg, rest @ ..] = args else {
        return Err("Usage: sorane-card etax-build MANIFEST.json OUTPUT.xtx [--sign [READER]]".into());
    };
    let manifest_path = Path::new(manifest_arg);
    let output_path = Path::new(output_arg);
    if output_path.symlink_metadata().is_ok() {
        return Err(format!("Output already exists: {}", output_path.display()));
    }
    let (sign, reader_name) = match rest {
        [] => (false, None),
        [flag] if flag == "--sign" => (true, None),
        [flag, reader] if flag == "--sign" => {
            let r = reader.to_str().ok_or("Reader name must be UTF-8")?;
            (true, Some(r))
        }
        _ => {
            return Err(
                "Usage: sorane-card etax-build MANIFEST.json OUTPUT.xtx [--sign [READER]]".into(),
            );
        }
    };

    let manifest_bytes = read_file(manifest_path, 1024 * 1024)?;
    let cli: CliEtaxManifest = serde_json::from_slice(&manifest_bytes)
        .map_err(|e| format!("Invalid e-Tax manifest JSON in {}: {e}", manifest_path.display()))?;
    let base_dir = manifest_path.parent().unwrap_or_else(|| Path::new("."));

    let is_eltax = cli.domain == "eltax";
    let domain = match cli.domain.as_str() {
        "shotoku" | "eltax" => sorane_etax::TaxDomain::Shotoku,
        "hojin" => sorane_etax::TaxDomain::Hojin,
        "shohi" => sorane_etax::TaxDomain::Shohi,
        "shinsei" => sorane_etax::TaxDomain::Shinsei,
        "kyotsu" => sorane_etax::TaxDomain::Kyotsu,
        other => return Err(format!("Unsupported e-Tax/eLTAX domain: {other}")),
    };

    let mut forms = Vec::with_capacity(cli.forms.len() + cli.drafts.len() + 1);
    if let Some(tax_year) = cli.auto_koa110_year {
        let mut cert_bufs = Vec::with_capacity(cli.certificate_paths.len());
        for cert_path in &cli.certificate_paths {
            let p = resolve_rel(base_dir, cert_path);
            cert_bufs.push(read_file(&p, 16 * 1024 * 1024)?);
        }
        let cert_slices: Vec<&[u8]> = cert_bufs.iter().map(Vec::as_slice).collect();
        let draft = sorane_etax::IncomeTaxDraft::from_mixed_xmls(tax_year, &cert_slices)
            .map_err(|e| e.to_string())?;
        forms.push(sorane_etax::XtxContentForm {
            form_id: "KOA110".to_string(),
            xml_fragment: draft.build_koa110_fragment(),
        });
    }
    for draft in cli.drafts {
        forms.push(draft.to_xtx_content_form());
    }
    for f in cli.forms {
        let p = resolve_rel(base_dir, &f.xml_path);
        let bytes = read_file(&p, 32 * 1024 * 1024)?;
        let xml_fragment =
            String::from_utf8(bytes).map_err(|e| format!("Form XML is not UTF-8: {e}"))?;
        forms.push(sorane_etax::XtxContentForm {
            form_id: f.form_id,
            xml_fragment,
        });
    }

    let out_bytes = if is_eltax {
        let pkg = sorane_etax::EltaxPackage {
            header: sorane_etax::EltaxHeader::from_etax_header(&cli.header),
            forms,
        };
        if sign {
            let mut card = PcscCardTransport::connect(reader_name)?;
            let doc_signer = JpkiDocumentSigner::read(&mut card)?;
            eprintln!(
                "Sign eLTAX XML for {} as {:?}.",
                pkg.header.name, doc_signer.name
            );
            if prompt_secret("Type YES to confirm eLTAX XML-DSig signing: ")?.as_str() != "YES" {
                return Err("Signing was cancelled".into());
            }
            let pin = prompt_secret("JPKI signature PIN: ")?;
            let xml_signer = JpkiXmlSigner::new(&doc_signer, &mut card, pin);
            pkg.build_signed_xml(&xml_signer, Some("EltaxSig1"))
                .map_err(|e| e.to_string())?
        } else {
            pkg.build_unsigned_xml().map_err(|e| e.to_string())?
        }
    } else {
        let pkg = sorane_etax::XtxPackage {
            domain,
            header: cli.header,
            forms,
        };
        if sign {
            let mut card = PcscCardTransport::connect(reader_name)?;
            let doc_signer = JpkiDocumentSigner::read(&mut card)?;
            eprintln!(
                "Sign e-Tax .xtx for {} as {:?}.",
                pkg.header.nozeisha_nm, doc_signer.name
            );
            if prompt_secret("Type YES to confirm e-Tax XML-DSig signing: ")?.as_str() != "YES" {
                return Err("Signing was cancelled".into());
            }
            let pin = prompt_secret("JPKI signature PIN: ")?;
            let xml_signer = JpkiXmlSigner::new(&doc_signer, &mut card, pin);
            pkg.build_signed_xml(&xml_signer, Some("EtaxSig1"))
                .map_err(|e| e.to_string())?
        } else {
            pkg.build_unsigned_xml().map_err(|e| e.to_string())?
        }
    };

    write_new(output_path, &out_bytes)?;
    println!(
        "{}",
        serde_json::json!({
            "xtx_file": output_path.display().to_string(),
            "bytes": out_bytes.len(),
            "signed": sign,
        })
    );
    Ok(())
}

fn resolve_rel(base_dir: &Path, path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        base_dir.join(path)
    }
}

fn parse_api_flags(rest: &[OsString]) -> Result<(String, String), String> {
    let mut base_url = EgovApiConfig::default().base_url;
    let mut token_env = "EGOV_ACCESS_TOKEN".to_string();
    let mut i = 0;
    while i < rest.len() {
        let flag = rest[i].to_str().ok_or("CLI flag must be UTF-8")?;
        let val = rest
            .get(i + 1)
            .and_then(|v| v.to_str())
            .ok_or_else(|| format!("Missing value for {flag}"))?;
        match flag {
            "--base-url" => base_url = val.to_string(),
            "--token-env" => token_env = val.to_string(),
            other => return Err(format!("Unknown flag: {other}")),
        }
        i += 2;
    }
    Ok((base_url, token_env))
}

fn resolve_bearer_token(
    env_var: &str,
    prompt_secret: fn(&str) -> Result<Zeroizing<String>, String>,
) -> Result<Zeroizing<String>, String> {
    if let Ok(val) = std::env::var(env_var)
        && !val.trim().is_empty()
    {
        return Ok(Zeroizing::new(val));
    }
    prompt_secret(&format!("e-Gov Bearer token ({env_var}): "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn test_read(path: &Path, limit: usize) -> Result<Vec<u8>, String> {
        let bytes = fs::read(path).map_err(|e| e.to_string())?;
        if bytes.len() > limit {
            return Err("too large".into());
        }
        Ok(bytes)
    }

    fn test_write(path: &Path, bytes: &[u8]) -> Result<(), String> {
        fs::write(path, bytes).map_err(|e| e.to_string())
    }

    fn no_prompt(_: &str) -> Result<Zeroizing<String>, String> {
        Err("unexpected prompt".into())
    }

    #[test]
    fn egov_pack_builds_unsigned_zip_from_manifest_json() {
        let dir = tempfile::tempdir().unwrap();
        let form_path = dir.path().join("form.xml");
        fs::write(&form_path, "<Form><Name>Test</Name></Form>").unwrap();

        let manifest_path = dir.path().join("manifest.json");
        fs::write(
            &manifest_path,
            serde_json::json!({
                "procedure_id": "4950086801020000",
                "procedure_name": "雇用保険被保険者資格取得届",
                "forms": [
                    {
                        "file_name": "forms/4950086801020000.xml",
                        "form_id": "F001",
                        "xml_path": "form.xml"
                    }
                ]
            })
            .to_string(),
        )
        .unwrap();

        let output_zip = dir.path().join("out.zip");
        let args = vec![manifest_path.into_os_string(), output_zip.clone().into_os_string()];
        egov_pack(&args, test_read, test_write, no_prompt).expect("egov_pack succeeds");
        assert!(output_zip.exists());
        let bytes = fs::read(&output_zip).unwrap();
        assert!(bytes.starts_with(b"PK\x03\x04"));
    }

    #[test]
    fn parse_api_flags_accepts_base_url_and_token_env() {
        let args = vec![
            OsString::from("--base-url"),
            OsString::from("https://docs.sorane.dev/api/egov-shinsei"),
            OsString::from("--token-env"),
            OsString::from("MY_TOKEN"),
        ];
        let (url, env) = parse_api_flags(&args).unwrap();
        assert_eq!(url, "https://docs.sorane.dev/api/egov-shinsei");
        assert_eq!(env, "MY_TOKEN");
    }
}
