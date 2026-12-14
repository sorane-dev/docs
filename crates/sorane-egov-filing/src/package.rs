use std::collections::BTreeSet;
use std::fmt::Write as _;

use ibis_ooxml::zip::{EntryMeta, Writer as ZipWriter};

use crate::error::FilingError;
use crate::xmldsig_sign::{XmlSigner, sign_enveloped_xml_sha256, sign_xml_sha256_with_target};

/// Maximum e-Gov submission ZIP archive size: 100 MiB.
pub const MAX_ZIP_BYTES: usize = 100 * 1024 * 1024;
/// Maximum byte length of `<filename>.zip` in e-Gov submission.
pub const MAX_FILENAME_WITH_EXT_BYTES: usize = 256;
/// Maximum number of subdirectories inside an e-Gov submission ZIP.
pub const MAX_SUBDIRECTORIES: usize = 999;

/// Signature packaging format for e-Gov `DataRoot` manifests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignatureMode {
    /// 標準形式: Enveloped XML-DSig applied to the `DataRoot` manifest XML.
    Standard,
    /// 個別ファイル署名形式: Enveloped XML-DSig applied to each form XML and the `DataRoot` manifest.
    IndividualFile,
}

/// An application form XML included in an e-Gov submission package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormEntry {
    pub file_name: String,
    pub form_id: String,
    pub xml_bytes: Vec<u8>,
}

/// An attachment file (PDF, CSV, XML, etc.) included in an e-Gov submission package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachmentEntry {
    pub file_name: String,
    pub mime_type: String,
    pub description: String,
    pub bytes: Vec<u8>,
}

/// Metadata and payloads needed to assemble an e-Gov submission ZIP package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageManifest {
    pub procedure_id: String,
    pub procedure_name: String,
    pub applicant_name: Option<String>,
    pub signature_mode: SignatureMode,
    pub forms: Vec<FormEntry>,
    pub attachments: Vec<AttachmentEntry>,
}

/// Output of building (and optionally signing) an e-Gov submission package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuiltPackage {
    pub zip_file_name: String,
    pub manifest_xml: Vec<u8>,
    pub zip_bytes: Vec<u8>,
}

impl PackageManifest {
    /// Validate entry paths, subdirectory count, and filename length constraints.
    pub fn validate(&self, package_base_name: &str) -> Result<String, FilingError> {
        if self.procedure_id.trim().is_empty() {
            return Err(FilingError::InvalidInput("procedure_id must not be empty".into()));
        }
        if self.forms.is_empty() {
            return Err(FilingError::InvalidInput("at least one form entry is required".into()));
        }
        let base = package_base_name.trim();
        if base.is_empty() || base.contains('/') || base.contains('\\') || base.contains("..") {
            return Err(FilingError::InvalidInput(format!(
                "invalid package_base_name: {package_base_name}"
            )));
        }
        let zip_file_name = if base.ends_with(".zip") {
            base.to_string()
        } else {
            format!("{base}.zip")
        };
        if zip_file_name.len() > MAX_FILENAME_WITH_EXT_BYTES {
            return Err(FilingError::LimitExceeded(format!(
                "zip filename exceeds {MAX_FILENAME_WITH_EXT_BYTES} bytes: {}",
                zip_file_name.len()
            )));
        }

        let mut dirs = BTreeSet::new();
        let mut seen_names = BTreeSet::new();

        for form in &self.forms {
            validate_entry_path(&form.file_name, &mut dirs, &mut seen_names)?;
        }
        for att in &self.attachments {
            validate_entry_path(&att.file_name, &mut dirs, &mut seen_names)?;
        }
        if dirs.len() > MAX_SUBDIRECTORIES {
            return Err(FilingError::LimitExceeded(format!(
                "subdirectory count {} exceeds limit {MAX_SUBDIRECTORIES}",
                dirs.len()
            )));
        }

        Ok(zip_file_name)
    }

    /// Render the `DataRoot` 構成管理情報 XML (unsigned).
    pub fn build_data_root_xml(&self) -> Result<Vec<u8>, FilingError> {
        if self.procedure_id.trim().is_empty() {
            return Err(FilingError::InvalidInput("procedure_id must not be empty".into()));
        }
        let mode_label = match self.signature_mode {
            SignatureMode::Standard => "標準形式",
            SignatureMode::IndividualFile => "個別ファイル署名形式",
        };
        let mut xml = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<DataRoot>\n");
        let _ = writeln!(xml, "  <構成情報 Id=\"KouseiInfo\">");
        let _ = writeln!(xml, "    <署名形式>{mode_label}</署名形式>");
        let _ = writeln!(xml, "    <手続ID>{}</手続ID>", escape_xml(&self.procedure_id));
        let _ = writeln!(xml, "    <手続名>{}</手続名>", escape_xml(&self.procedure_name));
        if let Some(applicant) = &self.applicant_name
            && !applicant.trim().is_empty()
        {
            let _ = writeln!(xml, "    <申請者名>{}</申請者名>", escape_xml(applicant.trim()));
        }
        let _ = writeln!(xml, "    <様式一覧>");
        for form in &self.forms {
            let _ = writeln!(
                xml,
                "      <様式 様式ID=\"{}\" ファイル名=\"{}\"/>",
                escape_xml(&form.form_id),
                escape_xml(&form.file_name),
            );
        }
        let _ = writeln!(xml, "    </様式一覧>");
        if !self.attachments.is_empty() {
            let _ = writeln!(xml, "    <添付書類一覧>");
            for att in &self.attachments {
                let _ = writeln!(
                    xml,
                    "      <添付書類 ファイル名=\"{}\" 種別=\"{}\">{}</添付書類>",
                    escape_xml(&att.file_name),
                    escape_xml(&att.mime_type),
                    escape_xml(&att.description),
                );
            }
            let _ = writeln!(xml, "    </添付書類一覧>");
        }
        let _ = writeln!(xml, "  </構成情報>");
        xml.push_str("</DataRoot>");
        Ok(xml.into_bytes())
    }

    /// Build the e-Gov submission ZIP package, optionally signing with `XmlSigner`.
    pub fn build_package(
        &self,
        package_base_name: &str,
        signer: Option<&dyn XmlSigner>,
    ) -> Result<BuiltPackage, FilingError> {
        let zip_file_name = self.validate(package_base_name)?;
        let unsigned_manifest = self.build_data_root_xml()?;
        let manifest_xml = match signer {
            Some(s) => sign_xml_sha256_with_target(
                &unsigned_manifest,
                Some("KouseiInfo"),
                s,
                Some("DataRootSig"),
            )?,
            None => unsigned_manifest,
        };

        let mut writer = ZipWriter::new();
        let meta = EntryMeta::new();
        writer
            .add("構成管理情報.xml", meta, &manifest_xml)
            .map_err(|e| FilingError::Zip(e.to_string()))?;

        for (idx, form) in self.forms.iter().enumerate() {
            let form_bytes = match (self.signature_mode, signer) {
                (SignatureMode::IndividualFile, Some(s)) => {
                    let sig_id = format!("FormSig{}", idx + 1);
                    sign_enveloped_xml_sha256(&form.xml_bytes, s, Some(&sig_id))?
                }
                _ => form.xml_bytes.clone(),
            };
            writer
                .add(&form.file_name, meta, &form_bytes)
                .map_err(|e| FilingError::Zip(e.to_string()))?;
        }

        for att in &self.attachments {
            writer
                .add(&att.file_name, meta, &att.bytes)
                .map_err(|e| FilingError::Zip(e.to_string()))?;
        }

        let zip_bytes = writer
            .finish()
            .map_err(|e| FilingError::Zip(e.to_string()))?;
        if zip_bytes.len() > MAX_ZIP_BYTES {
            return Err(FilingError::LimitExceeded(format!(
                "ZIP archive size {} bytes exceeds 100 MiB limit ({MAX_ZIP_BYTES})",
                zip_bytes.len()
            )));
        }

        Ok(BuiltPackage {
            zip_file_name,
            manifest_xml,
            zip_bytes,
        })
    }
}

fn validate_entry_path(
    path: &str,
    dirs: &mut BTreeSet<String>,
    seen_names: &mut BTreeSet<String>,
) -> Result<(), FilingError> {
    if path.is_empty() || path.starts_with('/') || path.contains('\\') || path.contains('\0') {
        return Err(FilingError::InvalidInput(format!("invalid entry path: {path}")));
    }
    if path.split('/').any(|seg| seg.is_empty() || seg == "." || seg == "..") {
        return Err(FilingError::InvalidInput(format!(
            "entry path contains invalid segment: {path}"
        )));
    }
    if path.len() + 4 > MAX_FILENAME_WITH_EXT_BYTES {
        return Err(FilingError::LimitExceeded(format!(
            "entry path too long: {path}"
        )));
    }
    if !seen_names.insert(path.to_string()) {
        return Err(FilingError::InvalidInput(format!(
            "duplicate entry path in package: {path}"
        )));
    }
    let mut prefix = String::new();
    let parts: Vec<&str> = path.split('/').collect();
    for dir in &parts[..parts.len().saturating_sub(1)] {
        if !prefix.is_empty() {
            prefix.push('/');
        }
        prefix.push_str(dir);
        dirs.insert(prefix.clone());
    }
    Ok(())
}

fn escape_xml(s: &str) -> String {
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
    use ibis_ooxml::zip::Archive;
    use rsa::Pkcs1v15Sign;
    use rsa::pkcs8::DecodePrivateKey;
    use sha2::{Digest, Sha256};
    use std::sync::Arc;

    const TEST_KEY_DER: &[u8] =
        include_bytes!("../../ibis-pdf/tests/fixtures/signatures/synthetic-signing-key.der");
    const TEST_CERT_DER: &[u8] =
        include_bytes!("../../ibis-pdf/tests/fixtures/signatures/synthetic-signing-cert.der");

    struct TestSigner(rsa::RsaPrivateKey);
    impl XmlSigner for TestSigner {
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

    #[test]
    fn builds_signed_standard_package_and_verifies() {
        let key = rsa::RsaPrivateKey::from_pkcs8_der(TEST_KEY_DER).unwrap();
        let signer = TestSigner(key);
        let manifest = PackageManifest {
            procedure_id: "4950086801020000".into(),
            procedure_name: "雇用保険被保険者資格取得届".into(),
            applicant_name: Some("空音 太郎".into()),
            signature_mode: SignatureMode::Standard,
            forms: vec![FormEntry {
                file_name: "forms/4950086801020000.xml".into(),
                form_id: "F001".into(),
                xml_bytes: b"<Form><Name>Test</Name></Form>".to_vec(),
            }],
            attachments: vec![AttachmentEntry {
                file_name: "attachments/proof.pdf".into(),
                mime_type: "application/pdf".into(),
                description: "本人確認書類".into(),
                bytes: b"%PDF-1.4\n".to_vec(),
            }],
        };

        let built = manifest
            .build_package("egov_submission_001", Some(&signer))
            .expect("package build succeeds");
        assert_eq!(built.zip_file_name, "egov_submission_001.zip");

        let archive = Archive::new(Arc::from(built.zip_bytes)).expect("valid ZIP");
        let names: Vec<&str> = archive.entries().iter().map(|e| e.name.as_str()).collect();
        assert!(names.contains(&"構成管理情報.xml"));
        assert!(names.contains(&"forms/4950086801020000.xml"));
        assert!(names.contains(&"attachments/proof.pdf"));

        let checks = verify_standalone_xml_signatures(&built.manifest_xml);
        assert_eq!(checks.len(), 1);
        assert_eq!(checks[0].signature_check, Check::Match);
    }

    #[test]
    fn rejects_exceeding_999_subdirectories() {
        let forms = (0..1000)
            .map(|i| FormEntry {
                file_name: format!("dir{i:04}/form.xml"),
                form_id: format!("F{i}"),
                xml_bytes: b"<Form/>".to_vec(),
            })
            .collect();
        let manifest = PackageManifest {
            procedure_id: "4950086801020000".into(),
            procedure_name: "Test".into(),
            applicant_name: None,
            signature_mode: SignatureMode::Standard,
            forms,
            attachments: vec![],
        };
        let err = manifest.validate("pkg").unwrap_err();
        assert!(matches!(err, FilingError::LimitExceeded(_)));
    }
}
