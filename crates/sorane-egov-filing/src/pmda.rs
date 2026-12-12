use std::collections::BTreeSet;
use std::fmt::Write as _;

use ibis_ooxml::zip::{EntryMeta, Writer as ZipWriter};
use serde::{Deserialize, Serialize};

use crate::error::FilingError;
use crate::preflight::{
    FilePreflightResult, IssueSeverity, PreflightIssue, PreflightProfile, inspect_submission_file,
    validate_relative_archive_path,
};

/// MHLW FD Application XML draft (医薬品・医療機器製造販売承認/届出等).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FdApplicationDraft {
    /// Form code such as `J11` (医薬品製造販売承認申請書) or `E11` (医療機器).
    pub form_code: String,
    pub applicant_name: String,
    #[serde(default)]
    pub applicant_address: Option<String>,
    #[serde(default)]
    pub license_number: Option<String>,
    pub product_name: String,
    #[serde(default)]
    pub generic_name: Option<String>,
    #[serde(default)]
    pub application_date: Option<String>,
}

impl FdApplicationDraft {
    pub fn validate(&self) -> Vec<PreflightIssue> {
        let mut issues = Vec::new();
        if self.form_code.trim().is_empty() {
            issues.push(PreflightIssue {
                severity: IssueSeverity::Error,
                code: "FD_FORM_CODE_EMPTY".into(),
                message: "FD申請の様式コードが空です".into(),
            });
        }
        if self.applicant_name.trim().is_empty() {
            issues.push(PreflightIssue {
                severity: IssueSeverity::Error,
                code: "FD_APPLICANT_EMPTY".into(),
                message: "申請者氏名・名称が空です".into(),
            });
        }
        if self.product_name.trim().is_empty() {
            issues.push(PreflightIssue {
                severity: IssueSeverity::Error,
                code: "FD_PRODUCT_NAME_EMPTY".into(),
                message: "販売名・品目名が空です".into(),
            });
        }
        issues
    }

    /// Render MHLW FD Application XML.
    pub fn build_fd_xml(&self) -> Result<Vec<u8>, FilingError> {
        let issues = self.validate();
        if let Some(err) = issues.iter().find(|i| i.severity == IssueSeverity::Error) {
            return Err(FilingError::InvalidInput(err.message.clone()));
        }
        let mut xml = String::with_capacity(1024);
        xml.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
        let _ = writeln!(xml, "<FD_SHINSEI form=\"{}\">", escape_xml(self.form_code.trim()));
        xml.push_str("  <SHINSEISHA>\n");
        let _ = writeln!(xml, "    <SHIMEI>{}</SHIMEI>", escape_xml(self.applicant_name.trim()));
        if let Some(adr) = &self.applicant_address {
            let _ = writeln!(xml, "    <JUSHO>{}</JUSHO>", escape_xml(adr.trim()));
        }
        if let Some(lic) = &self.license_number {
            let _ = writeln!(xml, "    <KYOKA_NO>{}</KYOKA_NO>", escape_xml(lic.trim()));
        }
        xml.push_str("  </SHINSEISHA>\n");
        xml.push_str("  <HINMOKU>\n");
        let _ = writeln!(xml, "    <HANBAIMEI>{}</HANBAIMEI>", escape_xml(self.product_name.trim()));
        if let Some(generic) = &self.generic_name {
            let _ = writeln!(xml, "    <IPPANMEI>{}</IPPANMEI>", escape_xml(generic.trim()));
        }
        xml.push_str("  </HINMOKU>\n");
        if let Some(dt) = &self.application_date {
            let _ = writeln!(xml, "  <SHINSEI_DAY>{}</SHINSEI_DAY>", escape_xml(dt.trim()));
        }
        xml.push_str("</FD_SHINSEI>");
        Ok(xml.into_bytes())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EctdModule {
    M1,
    M2,
    M3,
    M4,
    M5,
}

impl EctdModule {
    pub fn dir_name(self) -> &'static str {
        match self {
            Self::M1 => "m1",
            Self::M2 => "m2",
            Self::M3 => "m3",
            Self::M4 => "m4",
            Self::M5 => "m5",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EctdLeaf {
    pub id: String,
    pub module: EctdModule,
    pub title: String,
    /// Relative path inside the module directory (e.g. `jp/12-application-form.pdf`).
    pub relative_path: String,
    #[serde(default = "default_operation")]
    pub operation: String,
    pub pdf_bytes: Vec<u8>,
}

fn default_operation() -> String {
    "new".to_string()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EctdPreflightReport {
    pub valid: bool,
    pub issues: Vec<PreflightIssue>,
    pub files: Vec<FilePreflightResult>,
}

/// PMDA eCTD sequence packager and validator (ICH M8 / JP Regional M1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EctdSequencePackage {
    pub sequence_number: String,
    pub applicant_name: String,
    pub product_name: String,
    pub leaves: Vec<EctdLeaf>,
}

impl EctdSequencePackage {
    /// Inspect all eCTD PDF leaves for font embedding, bookmarks, non-empty payloads, and sequence format.
    pub fn preflight(&self) -> EctdPreflightReport {
        let mut issues = Vec::new();
        let mut files = Vec::new();
        if self.sequence_number.len() != 4
            || !self.sequence_number.chars().all(|c| c.is_ascii_digit())
        {
            issues.push(PreflightIssue {
                severity: IssueSeverity::Error,
                code: "ECTD_SEQUENCE_INVALID".into(),
                message: format!(
                    "eCTD シーケンス番号は4桁の数字である必要があります: '{}'",
                    self.sequence_number
                ),
            });
        }
        if self.leaves.is_empty() {
            issues.push(PreflightIssue {
                severity: IssueSeverity::Error,
                code: "ECTD_LEAVES_EMPTY".into(),
                message: "eCTD リーフ文書が1件もありません".into(),
            });
        }
        let mut seen_paths = BTreeSet::new();
        for leaf in &self.leaves {
            let rel = leaf.relative_path.trim_start_matches('/');
            match validate_relative_archive_path(rel) {
                Err(msg) => issues.push(PreflightIssue {
                    severity: IssueSeverity::Error,
                    code: "ECTD_INVALID_PATH".into(),
                    message: msg,
                }),
                Ok(clean) => {
                    let full = format!("{}/{}/{}", self.sequence_number, leaf.module.dir_name(), clean);
                    if !seen_paths.insert(full.clone()) {
                        issues.push(PreflightIssue {
                            severity: IssueSeverity::Error,
                            code: "ECTD_DUPLICATE_PATH".into(),
                            message: format!("重複した eCTD リーフパスです: '{full}'"),
                        });
                    }
                }
            }
            let full_path = format!(
                "{}/{}/{}",
                self.sequence_number,
                leaf.module.dir_name(),
                rel
            );
            let res = inspect_submission_file(
                &full_path,
                &leaf.pdf_bytes,
                PreflightProfile::GenericPdfSubmission,
            );
            issues.extend(res.issues.clone());
            files.push(res);
        }
        let valid = !issues.iter().any(|i| i.severity == IssueSeverity::Error);
        EctdPreflightReport {
            valid,
            issues,
            files,
        }
    }

    /// Render `index.xml` (ICH eCTD backbone for Modules 2-5 with SHA-256 checksums).
    pub fn build_index_xml(&self) -> String {
        let report = self.preflight();
        let mut xml = String::with_capacity(2048);
        xml.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
        xml.push_str("<ectd:ectd xmlns:ectd=\"http://www.ich.org/ectd\" xmlns:xlink=\"http://www.w3.org/1999/xlink\" dtd-version=\"3.2\">\n");
        for (leaf, file) in self.leaves.iter().zip(report.files.iter()) {
            if leaf.module == EctdModule::M1 {
                continue;
            }
            let href = format!(
                "{}/{}",
                leaf.module.dir_name(),
                leaf.relative_path.trim_start_matches('/')
            );
            let _ = writeln!(
                xml,
                "  <leaf ID=\"{}\" operation=\"{}\" checksum=\"{}\" checksum-type=\"sha-256\" xlink:href=\"{}\"><title>{}</title></leaf>",
                escape_xml(&leaf.id),
                escape_xml(&leaf.operation),
                file.sha256,
                escape_xml(&href),
                escape_xml(&leaf.title)
            );
        }
        xml.push_str("</ectd:ectd>");
        xml
    }

    /// Render `m1/jp/jp-regional.xml` (PMDA JP Regional Module 1).
    pub fn build_jp_regional_xml(&self) -> String {
        let report = self.preflight();
        let mut xml = String::with_capacity(2048);
        xml.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
        xml.push_str("<jp:ectd-jp xmlns:jp=\"http://www.pmda.go.jp/ectd\" xmlns:xlink=\"http://www.w3.org/1999/xlink\">\n");
        xml.push_str("  <jp-administrative-information>\n");
        let _ = writeln!(xml, "    <applicant>{}</applicant>", escape_xml(&self.applicant_name));
        let _ = writeln!(xml, "    <product-name>{}</product-name>", escape_xml(&self.product_name));
        let _ = writeln!(xml, "    <sequence-number>{}</sequence-number>", escape_xml(&self.sequence_number));
        xml.push_str("  </jp-administrative-information>\n");
        for (leaf, file) in self.leaves.iter().zip(report.files.iter()) {
            if leaf.module != EctdModule::M1 {
                continue;
            }
            let href = leaf.relative_path.trim_start_matches('/');
            let _ = writeln!(
                xml,
                "  <leaf ID=\"{}\" operation=\"{}\" checksum=\"{}\" checksum-type=\"sha-256\" xlink:href=\"{}\"><title>{}</title></leaf>",
                escape_xml(&leaf.id),
                escape_xml(&leaf.operation),
                file.sha256,
                escape_xml(href),
                escape_xml(&leaf.title)
            );
        }
        xml.push_str("</jp:ectd-jp>");
        xml
    }

    /// Assemble the eCTD sequence ZIP archive (`<seq>/index.xml`, `<seq>/m1/jp/jp-regional.xml`, and leaf PDFs).
    pub fn build_sequence_zip(&self) -> Result<Vec<u8>, FilingError> {
        let report = self.preflight();
        if let Some(err) = report
            .issues
            .iter()
            .find(|i| i.severity == IssueSeverity::Error)
        {
            return Err(FilingError::InvalidInput(err.message.clone()));
        }

        let mut writer = ZipWriter::new();
        let meta = EntryMeta::new();
        let seq = &self.sequence_number;
        writer
            .add(&format!("{seq}/index.xml"), meta, self.build_index_xml().as_bytes())
            .map_err(|e| FilingError::Zip(e.to_string()))?;
        writer
            .add(
                &format!("{seq}/m1/jp/jp-regional.xml"),
                meta,
                self.build_jp_regional_xml().as_bytes(),
            )
            .map_err(|e| FilingError::Zip(e.to_string()))?;
        for leaf in &self.leaves {
            let path = format!(
                "{seq}/{}/{}",
                leaf.module.dir_name(),
                leaf.relative_path.trim_start_matches('/')
            );
            writer
                .add(&path, meta, &leaf.pdf_bytes)
                .map_err(|e| FilingError::Zip(e.to_string()))?;
        }
        writer.finish().map_err(|e| FilingError::Zip(e.to_string()))
    }
}

fn escape_xml(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_fd_xml_and_ectd_sequence_zip_with_preflight() {
        let fd = FdApplicationDraft {
            form_code: "J11".into(),
            applicant_name: "空音製薬株式会社".into(),
            applicant_address: Some("東京都中央区1-1".into()),
            license_number: Some("13A1X00001".into()),
            product_name: "ソラネ錠10mg".into(),
            generic_name: Some("ソラネ塩酸塩".into()),
            application_date: Some("2026-12-12".into()),
        };
        assert!(fd.validate().is_empty());
        let fd_xml = String::from_utf8(fd.build_fd_xml().unwrap()).unwrap();
        assert!(fd_xml.contains("<FD_SHINSEI form=\"J11\">"));
        assert!(fd_xml.contains("ソラネ錠10mg"));

        let pkg = EctdSequencePackage {
            sequence_number: "0000".into(),
            applicant_name: "空音製薬株式会社".into(),
            product_name: "ソラネ錠10mg".into(),
            leaves: vec![
                EctdLeaf {
                    id: "leaf-m1-app".into(),
                    module: EctdModule::M1,
                    title: "承認申請書".into(),
                    relative_path: "jp/12-application.pdf".into(),
                    operation: "new".into(),
                    pdf_bytes: b"%PDF-1.7\n/FontFile2\n/Outlines\n%%EOF".to_vec(),
                },
                EctdLeaf {
                    id: "leaf-m2-summary".into(),
                    module: EctdModule::M2,
                    title: "CTD概要".into(),
                    relative_path: "22-intro/intro.pdf".into(),
                    operation: "new".into(),
                    pdf_bytes: b"%PDF-1.7\n/FontFile2\n/Outlines\n%%EOF".to_vec(),
                },
            ],
        };
        let preflight = pkg.preflight();
        assert!(preflight.valid, "issues: {:?}", preflight.issues);
        let index_xml = pkg.build_index_xml();
        assert!(index_xml.contains("checksum-type=\"sha-256\""));
        assert!(index_xml.contains("m2/22-intro/intro.pdf"));
        let jp_xml = pkg.build_jp_regional_xml();
        assert!(jp_xml.contains("jp/12-application.pdf"));
        let zip = pkg.build_sequence_zip().unwrap();
        assert!(zip.starts_with(b"PK\x03\x04"));
        let archive = ibis_ooxml::zip::Archive::new(std::sync::Arc::from(zip)).unwrap();
        let names: Vec<&str> = archive.entries().iter().map(|e| e.name.as_str()).collect();
        assert!(names.contains(&"0000/index.xml"));
        assert!(names.contains(&"0000/m1/jp/jp-regional.xml"));
        assert!(names.contains(&"0000/m1/jp/12-application.pdf"));
        assert!(names.contains(&"0000/m2/22-intro/intro.pdf"));

        let mut bad_seq = pkg.clone();
        bad_seq.sequence_number = "12".into();
        assert!(bad_seq.build_sequence_zip().is_err());

        let mut bad_path = pkg;
        bad_path.leaves[0].relative_path = "../../secret.pdf".into();
        assert!(bad_path.build_sequence_zip().is_err());
    }
}
