use std::collections::BTreeSet;
use std::fmt::Write as _;

use ibis_ooxml::zip::{EntryMeta, Writer as ZipWriter};
use serde::{Deserialize, Serialize};

use crate::error::FilingError;
use crate::preflight::{
    FilePreflightResult, IssueSeverity, PreflightIssue, PreflightProfile, inspect_submission_file,
    validate_relative_archive_path,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MojRegistrationKind {
    /// 商業・法人登記（設立・役員変更等）
    Commercial,
    /// 不動産登記（所有権移転・抵当権設定等）
    RealEstate,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MojAttachment {
    pub file_name: String,
    pub document_title: String,
    pub bytes: Vec<u8>,
}

/// MOJ (法務局 登記・供託オンライン申請) registration draft.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MojRegistrationDraft {
    pub kind: MojRegistrationKind,
    /// 登記の目的 (例: "株式会社設立登記", "取締役変更登記")
    pub purpose: String,
    /// 商号・法人名 または 不動産表示/申請人名
    pub applicant_or_entity_name: String,
    #[serde(default)]
    pub corporate_number: Option<String>,
    pub head_office_or_address: String,
    #[serde(default)]
    pub representative_name: Option<String>,
    pub registry_office: String,
    pub registration_tax_yen: u64,
    #[serde(default)]
    pub application_date: Option<String>,
    #[serde(default)]
    pub attachments: Vec<MojAttachment>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MojPreflightReport {
    pub valid: bool,
    pub issues: Vec<PreflightIssue>,
    pub files: Vec<FilePreflightResult>,
}

impl MojRegistrationDraft {
    pub fn preflight(&self) -> MojPreflightReport {
        let mut issues = Vec::new();
        let mut files = Vec::new();

        if self.purpose.trim().is_empty() {
            issues.push(PreflightIssue {
                severity: IssueSeverity::Error,
                code: "MOJ_PURPOSE_EMPTY".into(),
                message: "登記の目的が空です".into(),
            });
        }
        if self.applicant_or_entity_name.trim().is_empty() {
            issues.push(PreflightIssue {
                severity: IssueSeverity::Error,
                code: "MOJ_ENTITY_NAME_EMPTY".into(),
                message: "商号・申請人名称が空です".into(),
            });
        }
        if self.registry_office.trim().is_empty() {
            issues.push(PreflightIssue {
                severity: IssueSeverity::Error,
                code: "MOJ_OFFICE_EMPTY".into(),
                message: "管轄法務局が空です".into(),
            });
        }
        let mut seen_paths = BTreeSet::new();
        for att in &self.attachments {
            match validate_relative_archive_path(&att.file_name) {
                Err(msg) => issues.push(PreflightIssue {
                    severity: IssueSeverity::Error,
                    code: "MOJ_INVALID_PATH".into(),
                    message: msg,
                }),
                Ok(clean) => {
                    if !seen_paths.insert(clean.clone()) {
                        issues.push(PreflightIssue {
                            severity: IssueSeverity::Error,
                            code: "MOJ_DUPLICATE_PATH".into(),
                            message: format!("重複した添付ファイルパスです: '{clean}'"),
                        });
                    }
                }
            }
            let res = inspect_submission_file(
                &att.file_name,
                &att.bytes,
                PreflightProfile::GenericPdfSubmission,
            );
            issues.extend(res.issues.clone());
            files.push(res);
        }

        let valid = !issues.iter().any(|i| i.severity == IssueSeverity::Error);
        MojPreflightReport {
            valid,
            issues,
            files,
        }
    }

    /// Render MOJ registration application XML.
    pub fn build_registration_xml(&self) -> Result<Vec<u8>, FilingError> {
        let report = self.preflight();
        if let Some(err) = report
            .issues
            .iter()
            .find(|i| i.severity == IssueSeverity::Error)
        {
            return Err(FilingError::InvalidInput(err.message.clone()));
        }

        let kind_str = match self.kind {
            MojRegistrationKind::Commercial => "commercial",
            MojRegistrationKind::RealEstate => "real_estate",
        };
        let mut xml = String::with_capacity(2048);
        xml.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
        let _ = writeln!(xml, "<TOKI_SHINSEI kind=\"{kind_str}\">");
        let _ = writeln!(xml, "  <TOKI_MOKUTEKI>{}</TOKI_MOKUTEKI>", escape_xml(&self.purpose));
        let _ = writeln!(
            xml,
            "  <SHOGO_OR_SHIMEI>{}</SHOGO_OR_SHIMEI>",
            escape_xml(&self.applicant_or_entity_name)
        );
        if let Some(cn) = &self.corporate_number {
            let _ = writeln!(xml, "  <KAISHA_HOJIN_NO>{}</KAISHA_HOJIN_NO>", escape_xml(cn));
        }
        let _ = writeln!(
            xml,
            "  <HONTEN_OR_JUSHO>{}</HONTEN_OR_JUSHO>",
            escape_xml(&self.head_office_or_address)
        );
        if let Some(rep) = &self.representative_name {
            let _ = writeln!(xml, "  <DAIHYOSHA_NM>{}</DAIHYOSHA_NM>", escape_xml(rep));
        }
        let _ = writeln!(xml, "  <KANKATSU_HOMUKYOKU>{}</KANKATSU_HOMUKYOKU>", escape_xml(&self.registry_office));
        let _ = writeln!(xml, "  <TOROKU_MENKYO_ZEI>{}</TOROKU_MENKYO_ZEI>", self.registration_tax_yen);
        if let Some(dt) = &self.application_date {
            let _ = writeln!(xml, "  <SHINSEI_DAY>{}</SHINSEI_DAY>", escape_xml(dt));
        }
        if !self.attachments.is_empty() {
            xml.push_str("  <TENPU_SHORUI>\n");
            for (att, file) in self.attachments.iter().zip(report.files.iter()) {
                let _ = writeln!(
                    xml,
                    "    <SHORUI title=\"{}\" file=\"{}\" sha256=\"{}\"/>",
                    escape_xml(&att.document_title),
                    escape_xml(&att.file_name),
                    file.sha256
                );
            }
            xml.push_str("  </TENPU_SHORUI>\n");
        }
        xml.push_str("</TOKI_SHINSEI>");
        Ok(xml.into_bytes())
    }

    /// Assemble a ZIP package containing `registration.xml` and all attachment PDFs.
    pub fn build_submission_zip(&self) -> Result<Vec<u8>, FilingError> {
        let reg_xml = self.build_registration_xml()?;
        let mut writer = ZipWriter::new();
        let meta = EntryMeta::new();
        writer
            .add("registration.xml", meta, &reg_xml)
            .map_err(|e| FilingError::Zip(e.to_string()))?;
        for att in &self.attachments {
            writer
                .add(&format!("attachments/{}", att.file_name), meta, &att.bytes)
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
    fn builds_commercial_registration_xml_and_zip_with_preflight() {
        let draft = MojRegistrationDraft {
            kind: MojRegistrationKind::Commercial,
            purpose: "取締役変更登記".into(),
            applicant_or_entity_name: "空音株式会社".into(),
            corporate_number: Some("0100-01-123456".into()),
            head_office_or_address: "東京都千代田区1-1-1".into(),
            representative_name: Some("空音 太郎".into()),
            registry_office: "東京法務局".into(),
            registration_tax_yen: 10_000,
            application_date: Some("2026-12-12".into()),
            attachments: vec![MojAttachment {
                file_name: "gijiroku.pdf".into(),
                document_title: "株主総会議事録".into(),
                bytes: b"%PDF-1.7\n/FontFile2\n/Outlines\n%%EOF".to_vec(),
            }],
        };
        let preflight = draft.preflight();
        assert!(preflight.valid, "issues: {:?}", preflight.issues);
        let xml = String::from_utf8(draft.build_registration_xml().unwrap()).unwrap();
        assert!(xml.contains("<TOKI_SHINSEI kind=\"commercial\">"));
        assert!(xml.contains("取締役変更登記"));
        let zip = draft.build_submission_zip().unwrap();
        assert!(zip.starts_with(b"PK\x03\x04"));
        let archive = ibis_ooxml::zip::Archive::new(std::sync::Arc::from(zip)).unwrap();
        let names: Vec<&str> = archive.entries().iter().map(|e| e.name.as_str()).collect();
        assert!(names.contains(&"registration.xml"));
        assert!(names.contains(&"attachments/gijiroku.pdf"));

        let mut bad_path = draft.clone();
        bad_path.attachments[0].file_name = "../escape.pdf".into();
        assert!(bad_path.build_submission_zip().is_err());

        let mut empty_att = draft;
        empty_att.attachments[0].bytes.clear();
        assert!(empty_att.build_submission_zip().is_err());
    }
}
