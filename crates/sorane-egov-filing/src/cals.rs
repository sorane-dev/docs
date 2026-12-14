use std::collections::BTreeSet;
use std::fmt::Write as _;

use ibis_ooxml::zip::{EntryMeta, Writer as ZipWriter};
use serde::{Deserialize, Serialize};

use crate::error::FilingError;
use crate::preflight::{
    FilePreflightResult, IssueSeverity, PreflightIssue, PreflightProfile, inspect_submission_file,
    validate_relative_archive_path,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CalsProjectMeta {
    pub project_name: String,
    #[serde(default)]
    pub project_number: Option<String>,
    pub contractor_name: String,
    pub ordering_agency: String,
    #[serde(default)]
    pub completion_date: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CalsDrawingEntry {
    pub file_name: String,
    pub title: String,
    pub drawing_number: String,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CalsPhotoEntry {
    pub file_name: String,
    pub title: String,
    pub shooting_date: String,
    #[serde(default)]
    pub location: Option<String>,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CalsReportEntry {
    pub file_name: String,
    pub title: String,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CalsPreflightReport {
    pub valid: bool,
    pub issues: Vec<PreflightIssue>,
    pub files: Vec<FilePreflightResult>,
}

/// MLIT/municipal CALS/EC electronic delivery package builder and validator.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CalsDeliveryPackage {
    pub meta: CalsProjectMeta,
    pub drawings: Vec<CalsDrawingEntry>,
    pub photos: Vec<CalsPhotoEntry>,
    pub reports: Vec<CalsReportEntry>,
}

impl CalsDeliveryPackage {
    /// Validate CALS/EC directory/filename conventions and inspect all embedded files.
    pub fn preflight(&self) -> CalsPreflightReport {
        let mut issues = Vec::new();
        let mut files = Vec::new();

        if self.meta.project_name.trim().is_empty() {
            issues.push(PreflightIssue {
                severity: IssueSeverity::Error,
                code: "CALS_PROJECT_NAME_EMPTY".into(),
                message: "工事名・業務名が空です".into(),
            });
        }
        if self.meta.contractor_name.trim().is_empty() {
            issues.push(PreflightIssue {
                severity: IssueSeverity::Error,
                code: "CALS_CONTRACTOR_EMPTY".into(),
                message: "受注者名が空です".into(),
            });
        }

        let mut seen_paths = BTreeSet::new();
        for (dir, file_name, bytes) in self
            .drawings
            .iter()
            .map(|d| ("DRAWINGS", d.file_name.as_str(), d.bytes.as_slice()))
            .chain(
                self.photos
                    .iter()
                    .map(|p| ("PHOTO", p.file_name.as_str(), p.bytes.as_slice())),
            )
            .chain(
                self.reports
                    .iter()
                    .map(|r| ("REPORT", r.file_name.as_str(), r.bytes.as_slice())),
            )
        {
            match validate_relative_archive_path(file_name) {
                Err(msg) => issues.push(PreflightIssue {
                    severity: IssueSeverity::Error,
                    code: "CALS_INVALID_PATH".into(),
                    message: msg,
                }),
                Ok(clean) => {
                    let full = format!("{dir}/{clean}");
                    if !seen_paths.insert(full.clone()) {
                        issues.push(PreflightIssue {
                            severity: IssueSeverity::Error,
                            code: "CALS_DUPLICATE_PATH".into(),
                            message: format!("重複した納品ファイルパスです: '{full}'"),
                        });
                    }
                }
            }
            let res = inspect_submission_file(file_name, bytes, PreflightProfile::CalsEc);
            issues.extend(res.issues.clone());
            files.push(res);
        }

        let valid = !issues.iter().any(|i| i.severity == IssueSeverity::Error);
        CalsPreflightReport {
            valid,
            issues,
            files,
        }
    }

    /// Render `INDEX_C.XML` (工事管理項目).
    pub fn build_index_c_xml(&self) -> String {
        let mut xml = String::with_capacity(1024);
        xml.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
        xml.push_str("<工事管理項目>\n");
        xml.push_str("  <基礎情報>\n");
        let _ = writeln!(xml, "    <工事名称>{}</工事名称>", escape_xml(&self.meta.project_name));
        if let Some(num) = &self.meta.project_number {
            let _ = writeln!(xml, "    <工事番号>{}</工事番号>", escape_xml(num));
        }
        let _ = writeln!(xml, "    <発注機関名>{}</発注機関名>", escape_xml(&self.meta.ordering_agency));
        let _ = writeln!(xml, "    <受注者名>{}</受注者名>", escape_xml(&self.meta.contractor_name));
        if let Some(dt) = &self.meta.completion_date {
            let _ = writeln!(xml, "    <完成年月日>{}</完成年月日>", escape_xml(dt));
        }
        xml.push_str("  </基礎情報>\n");
        for rep in &self.reports {
            xml.push_str("  <報告書ファイル情報>\n");
            let _ = writeln!(xml, "    <報告書タイトル>{}</報告書タイトル>", escape_xml(&rep.title));
            let _ = writeln!(
                xml,
                "    <報告書ファイル名>REPORT/{}</報告書ファイル名>",
                escape_xml(&rep.file_name)
            );
            xml.push_str("  </報告書ファイル情報>\n");
        }
        xml.push_str("</工事管理項目>");
        xml
    }

    /// Render `DRAWING.XML` (図面情報).
    pub fn build_drawing_xml(&self) -> String {
        let mut xml = String::with_capacity(1024);
        xml.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
        xml.push_str("<図面管理>\n");
        for d in &self.drawings {
            xml.push_str("  <図面情報>\n");
            let _ = writeln!(xml, "    <図面番号>{}</図面番号>", escape_xml(&d.drawing_number));
            let _ = writeln!(xml, "    <図面名称>{}</図面名称>", escape_xml(&d.title));
            let _ = writeln!(xml, "    <図面ファイル名>{}</図面ファイル名>", escape_xml(&d.file_name));
            xml.push_str("  </図面情報>\n");
        }
        xml.push_str("</図面管理>");
        xml
    }

    /// Render `PHOTO.XML` (写真情報).
    pub fn build_photo_xml(&self) -> String {
        let mut xml = String::with_capacity(1024);
        xml.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
        xml.push_str("<写真管理>\n");
        for p in &self.photos {
            xml.push_str("  <写真情報>\n");
            let _ = writeln!(xml, "    <写真タイトル>{}</写真タイトル>", escape_xml(&p.title));
            let _ = writeln!(xml, "    <撮影年月日>{}</撮影年月日>", escape_xml(&p.shooting_date));
            if let Some(loc) = &p.location {
                let _ = writeln!(xml, "    <撮影箇所>{}</撮影箇所>", escape_xml(loc));
            }
            let _ = writeln!(xml, "    <写真ファイル名>{}</写真ファイル名>", escape_xml(&p.file_name));
            xml.push_str("  </写真情報>\n");
        }
        xml.push_str("</写真管理>");
        xml
    }

    /// Build a CALS/EC delivery ZIP archive containing `INDEX_C.XML`, `DRAWINGS/`, `PHOTO/`, and `REPORT/`.
    pub fn build_delivery_zip(&self) -> Result<Vec<u8>, FilingError> {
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
        writer
            .add("INDEX_C.XML", meta, self.build_index_c_xml().as_bytes())
            .map_err(|e| FilingError::Zip(e.to_string()))?;

        if !self.drawings.is_empty() {
            writer
                .add(
                    "DRAWINGS/DRAWING.XML",
                    meta,
                    self.build_drawing_xml().as_bytes(),
                )
                .map_err(|e| FilingError::Zip(e.to_string()))?;
            for d in &self.drawings {
                writer
                    .add(&format!("DRAWINGS/{}", d.file_name), meta, &d.bytes)
                    .map_err(|e| FilingError::Zip(e.to_string()))?;
            }
        }
        if !self.photos.is_empty() {
            writer
                .add("PHOTO/PHOTO.XML", meta, self.build_photo_xml().as_bytes())
                .map_err(|e| FilingError::Zip(e.to_string()))?;
            for p in &self.photos {
                writer
                    .add(&format!("PHOTO/{}", p.file_name), meta, &p.bytes)
                    .map_err(|e| FilingError::Zip(e.to_string()))?;
            }
        }
        for r in &self.reports {
            writer
                .add(&format!("REPORT/{}", r.file_name), meta, &r.bytes)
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
    fn builds_cals_xmls_and_delivery_zip_with_preflight() {
        let pkg = CalsDeliveryPackage {
            meta: CalsProjectMeta {
                project_name: "令和8年度道路改良工事".into(),
                project_number: Some("C-2026-001".into()),
                contractor_name: "空音建設株式会社".into(),
                ordering_agency: "国土交通省関東地方整備局".into(),
                completion_date: Some("2026-12-10".into()),
            },
            drawings: vec![CalsDrawingEntry {
                file_name: "DWG001.P21".into(),
                title: "平面図".into(),
                drawing_number: "D-01".into(),
                bytes: b"ISO-10303-21;\nEND-ISO-10303-21;".to_vec(),
            }],
            photos: vec![CalsPhotoEntry {
                file_name: "P000001.JPG".into(),
                title: "着工前全景".into(),
                shooting_date: "2026-04-01".into(),
                location: Some("測点No.1".into()),
                bytes: vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10],
            }],
            reports: vec![CalsReportEntry {
                file_name: "REP001.PDF".into(),
                title: "工事完成報告書".into(),
                bytes: b"%PDF-1.7\n/FontFile2\n%%EOF".to_vec(),
            }],
        };

        let report = pkg.preflight();
        assert!(report.valid, "issues: {:?}", report.issues);
        assert_eq!(report.files.len(), 3);
        let zip = pkg.build_delivery_zip().unwrap();
        assert!(zip.starts_with(b"PK\x03\x04"));
        let archive = ibis_ooxml::zip::Archive::new(std::sync::Arc::from(zip)).unwrap();
        let names: Vec<&str> = archive.entries().iter().map(|e| e.name.as_str()).collect();
        assert!(names.contains(&"INDEX_C.XML"));
        assert!(names.contains(&"DRAWINGS/DRAWING.XML"));
        assert!(names.contains(&"DRAWINGS/DWG001.P21"));
        assert!(names.contains(&"PHOTO/PHOTO.XML"));
        assert!(names.contains(&"PHOTO/P000001.JPG"));
        assert!(names.contains(&"REPORT/REP001.PDF"));

        let mut bad = pkg.clone();
        bad.drawings[0].file_name = "../evil.p21".into();
        assert!(bad.build_delivery_zip().is_err());

        let mut dup = pkg;
        dup.drawings.push(dup.drawings[0].clone());
        assert!(dup.build_delivery_zip().is_err());
    }
}
