use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PreflightProfile {
    JpoPatent,
    CalsEc,
    GenericPdfSubmission,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IssueSeverity {
    Error,
    Warning,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreflightIssue {
    pub severity: IssueSeverity,
    pub code: String,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DetectedFormat {
    Pdf,
    Jpeg,
    Png,
    Tiff,
    Sxf,
    Xml,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PdfInspection {
    pub version: Option<String>,
    pub has_embedded_fonts: bool,
    pub has_outlines: bool,
    pub page_count_hint: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FilePreflightResult {
    pub file_name: String,
    pub size_bytes: usize,
    pub sha256: String,
    pub detected_format: DetectedFormat,
    pub pdf_info: Option<PdfInspection>,
    pub issues: Vec<PreflightIssue>,
}

/// Inspect a submission attachment (PDF, image, CAD/SXF, XML) for common filing requirements.
pub fn inspect_submission_file(
    file_name: &str,
    bytes: &[u8],
    profile: PreflightProfile,
) -> FilePreflightResult {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let sha256 = format!("{:x}", hasher.finalize());
    let size_bytes = bytes.len();
    let mut issues = Vec::new();

    if size_bytes == 0 {
        issues.push(PreflightIssue {
            severity: IssueSeverity::Error,
            code: "PREFLIGHT_EMPTY_FILE".into(),
            message: format!("ファイル '{file_name}' が空です"),
        });
    }

    let detected_format = detect_format(file_name, bytes);
    let pdf_info = if detected_format == DetectedFormat::Pdf {
        let info = inspect_pdf_bytes(bytes);
        if !info.has_embedded_fonts {
            issues.push(PreflightIssue {
                severity: IssueSeverity::Warning,
                code: "PDF_FONTS_NOT_EMBEDDED".into(),
                message: format!(
                    "'{file_name}' に埋め込みフォント (/FontFile) が検出されませんでした（提出前 PDF/A 要件に注意）"
                ),
            });
        }
        if matches!(
            profile,
            PreflightProfile::GenericPdfSubmission | PreflightProfile::CalsEc
        ) && !info.has_outlines
            && info.page_count_hint > 3
        {
            issues.push(PreflightIssue {
                severity: IssueSeverity::Warning,
                code: "PDF_OUTLINES_MISSING".into(),
                message: format!(
                    "'{file_name}' にしおり (/Outlines) がありません（長文報告書はしおり付与推奨）"
                ),
            });
        }
        Some(info)
    } else {
        None
    };

    match profile {
        PreflightProfile::CalsEc => {
            let base = file_name.rsplit('/').next().unwrap_or(file_name);
            if !base
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
            {
                issues.push(PreflightIssue {
                    severity: IssueSeverity::Error,
                    code: "CALS_NON_ASCII_FILENAME".into(),
                    message: format!(
                        "CALS/EC 電子納品ファイル名は半角英数字・記号のみである必要があります: '{file_name}'"
                    ),
                });
            }
            if base.len() > 64 {
                issues.push(PreflightIssue {
                    severity: IssueSeverity::Warning,
                    code: "CALS_FILENAME_LONG".into(),
                    message: format!("ファイル名が長すぎます ({}文字): '{base}'", base.len()),
                });
            }
        }
        PreflightProfile::JpoPatent => {
            let ext = file_name
                .rsplit('.')
                .next()
                .unwrap_or("")
                .to_ascii_lowercase();
            if matches!(ext.as_str(), "tif" | "tiff" | "jpg" | "jpeg" | "bmp" | "png")
                && !matches!(
                    detected_format,
                    DetectedFormat::Tiff | DetectedFormat::Jpeg | DetectedFormat::Png
                )
            {
                issues.push(PreflightIssue {
                    severity: IssueSeverity::Warning,
                    code: "JPO_FIGURE_FORMAT_MISMATCH".into(),
                    message: format!("図面ファイル '{file_name}' の拡張子と実ヘッダが一致しません"),
                });
            }
        }
        PreflightProfile::GenericPdfSubmission => {}
    }

    FilePreflightResult {
        file_name: file_name.to_string(),
        size_bytes,
        sha256,
        detected_format,
        pdf_info,
        issues,
    }
}

/// Validate that a ZIP entry relative path is non-empty, uses forward slashes,
/// and contains no absolute prefixes, backslashes, NUL bytes, or `.`/`..` segments.
pub fn validate_relative_archive_path(path: &str) -> Result<String, String> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Err("アーカイブ内のファイルパスが空です".into());
    }
    if trimmed.starts_with('/') || trimmed.contains('\\') || trimmed.contains('\0') {
        return Err(format!("不正なアーカイブパスです: '{path}'"));
    }
    let parts: Vec<&str> = trimmed.split('/').collect();
    if parts.iter().any(|p| p.is_empty() || *p == "." || *p == "..") {
        return Err(format!("パストラバーサルまたは不正なセグメントが含まれています: '{path}'"));
    }
    Ok(trimmed.to_string())
}

fn detect_format(file_name: &str, bytes: &[u8]) -> DetectedFormat {
    if bytes.starts_with(b"%PDF-") {
        DetectedFormat::Pdf
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        DetectedFormat::Jpeg
    } else if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        DetectedFormat::Png
    } else if bytes.starts_with(b"II*\0") || bytes.starts_with(b"MM\0*") {
        DetectedFormat::Tiff
    } else if bytes.starts_with(b"ISO-10303-21;")
        || file_name.to_ascii_lowercase().ends_with(".sfc")
        || file_name.to_ascii_lowercase().ends_with(".p21")
    {
        DetectedFormat::Sxf
    } else if bytes
        .iter()
        .find(|b| !b.is_ascii_whitespace())
        .is_some_and(|b| *b == b'<')
    {
        DetectedFormat::Xml
    } else {
        DetectedFormat::Unknown
    }
}

fn inspect_pdf_bytes(bytes: &[u8]) -> PdfInspection {
    let version = bytes
        .strip_prefix(b"%PDF-")
        .and_then(|rest| rest.get(..3))
        .and_then(|v| std::str::from_utf8(v).ok())
        .map(str::to_string);
    let has_embedded_fonts = contains_subslice(bytes, b"/FontFile");
    let has_outlines = contains_subslice(bytes, b"/Outlines");
    let page_count_hint = count_subslice(bytes, b"/Type /Page")
        .saturating_sub(count_subslice(bytes, b"/Type /Pages"));
    PdfInspection {
        version,
        has_embedded_fonts,
        has_outlines,
        page_count_hint: page_count_hint.max(1),
    }
}

fn contains_subslice(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}

fn count_subslice(haystack: &[u8], needle: &[u8]) -> usize {
    haystack.windows(needle.len()).filter(|w| *w == needle).count()
}
