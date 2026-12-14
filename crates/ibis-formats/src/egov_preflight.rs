// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork

//! Pre-submission preflight checks for Japanese e-Gov electronic filing
//! packages and attachments (file size, filename rules, encryption/password
//! detection, magic-byte consistency, and digital signature status).

use std::collections::HashSet;
use std::fmt::Write;

use serde::Serialize;

use crate::format_util::{decode_xml_bytes, escape_md_cell, looks_like_xml};
use crate::xmldsig::{XmlSigCheck, verify_xml_signatures};
use crate::zip::Archive;

pub const EGOV_MAX_PACKAGE_BYTES: usize = 100 * 1024 * 1024;
pub const SORANE_SIGNING_MAX_BYTES: usize = 64 * 1024 * 1024;
pub const EGOV_MAX_FILENAME_BYTES: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PreflightSeverity {
    Error,
    Warning,
    Info,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PreflightFinding {
    pub severity: PreflightSeverity,
    pub code: &'static str,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct EgovFilePreflight {
    pub filename: String,
    pub byte_size: usize,
    pub detected_format: String,
    pub encrypted: bool,
    pub signed: Option<bool>,
    pub signature_summary: Option<String>,
    pub findings: Vec<PreflightFinding>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct EgovPackagePreflight {
    pub total_bytes: usize,
    pub file_count: usize,
    pub error_count: usize,
    pub warning_count: usize,
    pub ready_for_submission: bool,
    pub files: Vec<EgovFilePreflight>,
    pub package_findings: Vec<PreflightFinding>,
    pub markdown_summary: String,
}

pub struct EgovPreflightInput<'a> {
    pub filename: &'a str,
    pub bytes: &'a [u8],
}

fn push_finding(
    findings: &mut Vec<PreflightFinding>,
    severity: PreflightSeverity,
    code: &'static str,
    message: impl Into<String>,
) {
    findings.push(PreflightFinding {
        severity,
        code,
        message: message.into(),
    });
}

fn check_filename(filename: &str, findings: &mut Vec<PreflightFinding>) {
    if filename.is_empty() {
        push_finding(
            findings,
            PreflightSeverity::Error,
            "empty_filename",
            "ファイル名が空です。",
        );
        return;
    }
    if filename.len() > EGOV_MAX_FILENAME_BYTES {
        push_finding(
            findings,
            PreflightSeverity::Error,
            "filename_too_long",
            format!(
                "ファイル名が {} バイトあり、e-Gov の上限 ({} バイト) を超えています。",
                filename.len(),
                EGOV_MAX_FILENAME_BYTES
            ),
        );
    }
    let bad_chars = ['\\', '/', ':', '*', '?', '"', '<', '>', '|'];
    if filename.chars().any(|c| bad_chars.contains(&c) || c.is_control()) {
        push_finding(
            findings,
            PreflightSeverity::Error,
            "invalid_filename_chars",
            "ファイル名に使用できない文字（\\ / : * ? \" < > | または制御文字）が含まれています。",
        );
    }
    if filename.starts_with(' ')
        || filename.ends_with(' ')
        || filename.ends_with('.')
        || filename.contains('\u{3000}')
    {
        push_finding(
            findings,
            PreflightSeverity::Warning,
            "filename_portability_warning",
            "ファイル名の先頭・末尾の空白やピリオド、または全角スペースが含まれています（環境により受付エラーになる場合があります）。",
        );
    }
}

fn contains_bytes(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() || haystack.len() < needle.len() {
        return false;
    }
    haystack.windows(needle.len()).any(|w| w == needle)
}

fn zip_has_encrypted_entry(data: &[u8]) -> bool {
    // Scan local file header signatures (PK\x03\x04) for general purpose bit flag bit 0 (encrypted)
    let mut i = 0usize;
    let mut seen = 0usize;
    while i + 30 <= data.len() && seen < 1024 {
        if &data[i..i + 4] == b"PK\x03\x04" {
            seen += 1;
            let flags = u16::from_le_bytes([data[i + 6], data[i + 7]]);
            if (flags & 0x0001) != 0 {
                return true;
            }
            i += 30;
        } else {
            i += 1;
        }
    }
    false
}

fn is_cfb_magic(data: &[u8]) -> bool {
    data.starts_with(&[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1])
}

fn inspect_pdf(bytes: &[u8], findings: &mut Vec<PreflightFinding>) -> (bool, Option<bool>, Option<String>) {
    let encrypted = contains_bytes(bytes, b"/Encrypt");
    if encrypted {
        push_finding(
            findings,
            PreflightSeverity::Error,
            "encrypted_pdf",
            "PDF に暗号化・パスワード保護（/Encrypt）が設定されています。e-Gov 電子申請では暗号化 PDF は提出できません。",
        );
    }
    let has_sig_dict = contains_bytes(bytes, b"/ByteRange")
        && (contains_bytes(bytes, b"adbe.pkcs7.detached")
            || contains_bytes(bytes, b"ETSI.CAdES.detached")
            || contains_bytes(bytes, b"adbe.pkcs7.sha1"));
    let summary = if has_sig_dict {
        Some("PDF 承認署名あり (CMS/PKCS#7)".to_string())
    } else {
        Some("PDF 電子署名なし".to_string())
    };
    (encrypted, Some(has_sig_dict), summary)
}

fn inspect_ooxml_or_zip(
    ext: &str,
    bytes: &[u8],
    findings: &mut Vec<PreflightFinding>,
) -> (bool, Option<bool>, Option<String>) {
    if is_cfb_magic(bytes) && matches!(ext, "docx" | "xlsx" | "pptx") {
        push_finding(
            findings,
            PreflightSeverity::Error,
            "encrypted_office_package",
            "Office ファイルがパスワード保護（暗号化 CFB コンテナ）されています。提出前にパスワードを解除してください。",
        );
        return (true, None, Some("暗号化済み Office ファイル".to_string()));
    }

    if !bytes.starts_with(b"PK\x03\x04") {
        return (false, None, None);
    }

    let encrypted = zip_has_encrypted_entry(bytes);
    if encrypted {
        push_finding(
            findings,
            PreflightSeverity::Error,
            "encrypted_zip_entry",
            "ZIP アーカイブ内にパスワード保護（暗号化）されたエントリが含まれています。e-Gov ではパスワード付き ZIP は受付できません。",
        );
    }

    if let Ok(archive) = Archive::new(bytes) {
        let names = archive.names();
        if matches!(ext, "docx" | "xlsx" | "pptx") {
            let has_opc_sig = names
                .iter()
                .any(|n| n.starts_with("_xmlsignatures/") && n.ends_with(".xml"));
            let summary = if has_opc_sig {
                Some("Office OPC 電子署名あり".to_string())
            } else {
                Some("Office OPC 電子署名なし".to_string())
            };
            return (encrypted, Some(has_opc_sig), summary);
        }
        let xml_count = names
            .iter()
            .filter(|n| n.to_ascii_lowercase().ends_with(".xml"))
            .count();
        return (
            encrypted,
            None,
            Some(format!("ZIP 内 {} ファイル (XML {} 件)", names.len(), xml_count)),
        );
    }

    (encrypted, None, None)
}

fn inspect_xml(bytes: &[u8], findings: &mut Vec<PreflightFinding>) -> (Option<bool>, Option<String>) {
    let text = decode_xml_bytes(bytes);
    let checks = verify_xml_signatures(text.as_bytes());
    if checks.is_empty() {
        return (Some(false), Some("XML 電子署名なし".to_string()));
    }
    let has_mismatch = checks
        .iter()
        .any(|c| matches!(c.signature_check, XmlSigCheck::Mismatch));
    if has_mismatch {
        push_finding(
            findings,
            PreflightSeverity::Error,
            "xmldsig_mismatch",
            "XML 電子署名 (XMLDSig) の検証で不一致が検出されました。署名後にファイルが変更または破損している可能性があります。",
        );
        return (
            Some(true),
            Some(format!("XML 電子署名 {} 件（不一致あり）", checks.len())),
        );
    }
    let all_match = checks
        .iter()
        .all(|c| matches!(c.signature_check, XmlSigCheck::Match));
    let summary = if all_match {
        format!("XML 電子署名 {} 件（検証一致）", checks.len())
    } else {
        format!("XML 電子署名 {} 件（一部未対応/要確認）", checks.len())
    };
    (Some(true), Some(summary))
}

fn has_ascii_12_digit_run(bytes: &[u8]) -> bool {
    let mut run = 0usize;
    for (idx, &b) in bytes.iter().enumerate() {
        if b.is_ascii_digit() {
            run += 1;
        } else {
            if run == 12 {
                let prev_ok = idx < 13 || !bytes[idx - 13].is_ascii_digit();
                if prev_ok {
                    return true;
                }
            }
            run = 0;
        }
    }
    run == 12
}

pub fn preflight_egov_file(filename: &str, bytes: &[u8]) -> EgovFilePreflight {
    let mut findings = Vec::new();
    check_filename(filename, &mut findings);

    let byte_size = bytes.len();
    if byte_size == 0 {
        push_finding(
            &mut findings,
            PreflightSeverity::Error,
            "empty_file",
            "ファイルサイズが 0 バイトです。",
        );
    } else if byte_size > EGOV_MAX_PACKAGE_BYTES {
        push_finding(
            &mut findings,
            PreflightSeverity::Error,
            "exceeds_egov_100mb_limit",
            format!(
                "ファイルサイズ ({:.1} MiB) が e-Gov の上限 (100 MiB) を超えています。",
                byte_size as f64 / (1024.0 * 1024.0)
            ),
        );
    } else if byte_size > SORANE_SIGNING_MAX_BYTES {
        push_finding(
            &mut findings,
            PreflightSeverity::Warning,
            "exceeds_sorane_signing_64mb_limit",
            format!(
                "ファイルサイズ ({:.1} MiB) が soraneDocs マイナンバーカード署名の上限 (64 MiB) を超えています。",
                byte_size as f64 / (1024.0 * 1024.0)
            ),
        );
    }

    let ext = std::path::Path::new(filename)
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();

    let (detected_format, encrypted, signed, signature_summary) = if bytes.starts_with(b"%PDF-") {
        if ext != "pdf" && !ext.is_empty() {
            push_finding(
                &mut findings,
                PreflightSeverity::Warning,
                "extension_content_mismatch",
                format!("拡張子 `.{ext}` ですが、ファイル内容は PDF です。"),
            );
        }
        let (enc, sig, sum) = inspect_pdf(bytes, &mut findings);
        ("PDF".to_string(), enc, sig, sum)
    } else if bytes.starts_with(b"PK\x03\x04") || (is_cfb_magic(bytes) && matches!(ext.as_str(), "docx" | "xlsx" | "pptx")) {
        let fmt = match ext.as_str() {
            "docx" => "DOCX",
            "xlsx" => "XLSX",
            "pptx" => "PPTX",
            "zip" => "ZIP",
            _ => {
                if !ext.is_empty() {
                    push_finding(
                        &mut findings,
                        PreflightSeverity::Warning,
                        "extension_content_mismatch",
                        format!("拡張子 `.{ext}` ですが、ファイル内容は ZIP/OOXML コンテナです。"),
                    );
                }
                "ZIP"
            }
        };
        let (enc, sig, sum) = inspect_ooxml_or_zip(&ext, bytes, &mut findings);
        (fmt.to_string(), enc, sig, sum)
    } else if looks_like_xml(bytes) {
        if !matches!(ext.as_str(), "xml" | "xsl" | "xslt" | "") {
            push_finding(
                &mut findings,
                PreflightSeverity::Warning,
                "extension_content_mismatch",
                format!("拡張子 `.{ext}` ですが、ファイル内容は XML です。"),
            );
        }
        let (sig, sum) = inspect_xml(bytes, &mut findings);
        ("XML".to_string(), false, sig, sum)
    } else if ext == "p7s" {
        (
            "CMS Detached Signature (.p7s)".to_string(),
            false,
            Some(true),
            Some("分離署名ファイル (.p7s)".to_string()),
        )
    } else {
        if matches!(ext.as_str(), "pdf" | "zip" | "docx" | "xlsx" | "pptx" | "xml") && byte_size > 0 {
            push_finding(
                &mut findings,
                PreflightSeverity::Warning,
                "extension_content_mismatch",
                format!("拡張子 `.{ext}` に対してファイル先頭のマジックバイトが一致しません。"),
            );
        }
        let fmt = if ext.is_empty() {
            "Unknown".to_string()
        } else {
            ext.to_ascii_uppercase()
        };
        (fmt, false, None, None)
    };

    if matches!(ext.as_str(), "xml" | "csv" | "txt") && has_ascii_12_digit_run(bytes) {
        push_finding(
            &mut findings,
            PreflightSeverity::Info,
            "possible_my_number_12digits",
            "12桁の連続数字が含まれています。個人番号（マイナンバー）を含む場合は、提出先手続で要求されているか確認してください。",
        );
    }

    EgovFilePreflight {
        filename: filename.to_string(),
        byte_size,
        detected_format,
        encrypted,
        signed,
        signature_summary,
        findings,
    }
}

pub fn preflight_egov_package(inputs: &[EgovPreflightInput<'_>]) -> EgovPackagePreflight {
    let mut files = Vec::with_capacity(inputs.len());
    let mut package_findings = Vec::new();
    let mut total_bytes = 0usize;
    let mut seen_names: HashSet<String> = HashSet::new();

    for input in inputs {
        total_bytes = total_bytes.saturating_add(input.bytes.len());
        let lower = input.filename.to_ascii_lowercase();
        if !seen_names.insert(lower) {
            push_finding(
                &mut package_findings,
                PreflightSeverity::Error,
                "duplicate_filename",
                format!("ファイル名 `{}` が重複しています。", input.filename),
            );
        }
        files.push(preflight_egov_file(input.filename, input.bytes));
    }

    if inputs.is_empty() {
        push_finding(
            &mut package_findings,
            PreflightSeverity::Error,
            "no_files",
            "検査対象のファイルがありません。",
        );
    }
    if total_bytes > EGOV_MAX_PACKAGE_BYTES {
        push_finding(
            &mut package_findings,
            PreflightSeverity::Error,
            "package_exceeds_100mb",
            format!(
                "パッケージ合計サイズ ({:.1} MiB) が e-Gov の上限 (100 MiB) を超えています。",
                total_bytes as f64 / (1024.0 * 1024.0)
            ),
        );
    }

    let mut error_count = 0usize;
    let mut warning_count = 0usize;
    for f in &package_findings {
        match f.severity {
            PreflightSeverity::Error => error_count += 1,
            PreflightSeverity::Warning => warning_count += 1,
            PreflightSeverity::Info => {}
        }
    }
    for file in &files {
        for f in &file.findings {
            match f.severity {
                PreflightSeverity::Error => error_count += 1,
                PreflightSeverity::Warning => warning_count += 1,
                PreflightSeverity::Info => {}
            }
        }
    }
    let ready_for_submission = error_count == 0 && !files.is_empty();

    let mut md = String::from("# e-Gov 提出前プリフライト検査結果\n\n");
    let _ = writeln!(
        md,
        "- **判定**: {}\n- **対象ファイル数**: {} 件\n- **合計サイズ**: {} bytes ({:.2} MiB)\n- **エラー**: {} 件 / **警告**: {} 件\n",
        if ready_for_submission {
            "提出可能 (エラーなし)"
        } else {
            "要修正 (エラーあり)"
        },
        files.len(),
        total_bytes,
        total_bytes as f64 / (1024.0 * 1024.0),
        error_count,
        warning_count
    );

    if !package_findings.is_empty() {
        md.push_str("## パッケージ全体の指摘\n\n");
        for f in &package_findings {
            let sev = match f.severity {
                PreflightSeverity::Error => "ERROR",
                PreflightSeverity::Warning => "WARN",
                PreflightSeverity::Info => "INFO",
            };
            let _ = writeln!(md, "- **[{sev}]** (`{}`) {}", f.code, f.message);
        }
        md.push('\n');
    }

    if !files.is_empty() {
        md.push_str("## ファイル別検査\n\n| ファイル名 | 形式 | サイズ | 暗号化 | 電子署名 | 状態 |\n| --- | --- | ---: | --- | --- | --- |\n");
        for file in &files {
            let enc = if file.encrypted { "あり (NG)" } else { "なし" };
            let sig = file
                .signature_summary
                .as_deref()
                .unwrap_or(match file.signed {
                    Some(true) => "あり",
                    Some(false) => "なし",
                    None => "-",
                });
            let errs = file
                .findings
                .iter()
                .filter(|f| f.severity == PreflightSeverity::Error)
                .count();
            let warns = file
                .findings
                .iter()
                .filter(|f| f.severity == PreflightSeverity::Warning)
                .count();
            let status = if errs > 0 {
                format!("NG (エラー {errs})")
            } else if warns > 0 {
                format!("注意 (警告 {warns})")
            } else {
                "OK".to_string()
            };
            let _ = writeln!(
                md,
                "| `{}` | {} | {} | {} | {} | {} |",
                escape_md_cell(&file.filename),
                escape_md_cell(&file.detected_format),
                file.byte_size,
                enc,
                escape_md_cell(sig),
                status
            );
        }
        md.push('\n');

        for file in &files {
            if !file.findings.is_empty() {
                let _ = writeln!(md, "### `{}` の指摘事項\n", file.filename);
                for f in &file.findings {
                    let sev = match f.severity {
                        PreflightSeverity::Error => "ERROR",
                        PreflightSeverity::Warning => "WARN",
                        PreflightSeverity::Info => "INFO",
                    };
                    let _ = writeln!(md, "- **[{sev}]** (`{}`) {}", f.code, f.message);
                }
                md.push('\n');
            }
        }
    }

    EgovPackagePreflight {
        total_bytes,
        file_count: files.len(),
        error_count,
        warning_count,
        ready_for_submission,
        files,
        package_findings,
        markdown_summary: md,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passes_clean_pdf_and_xml_submission() {
        let pdf = b"%PDF-1.7\n1 0 obj<</Type/Catalog>>endobj\n/ByteRange [0 10 20 30]\n/SubFilter /adbe.pkcs7.detached\n%%EOF";
        let xml = b"<?xml version=\"1.0\" encoding=\"UTF-8\"?><Root><Item>ok</Item></Root>";
        let res = preflight_egov_package(&[
            EgovPreflightInput {
                filename: "tenpu.pdf",
                bytes: pdf,
            },
            EgovPreflightInput {
                filename: "shinsei.xml",
                bytes: xml,
            },
        ]);
        assert!(res.ready_for_submission);
        assert_eq!(res.error_count, 0);
        assert_eq!(res.files[0].signed, Some(true));
        assert!(res.markdown_summary.contains("提出可能"));
    }

    #[test]
    fn detects_encrypted_pdf_and_bad_filename() {
        let enc_pdf = b"%PDF-1.7\n1 0 obj<</Encrypt 2 0 R>>endobj\n%%EOF";
        let res = preflight_egov_package(&[EgovPreflightInput {
            filename: "bad:name?.pdf",
            bytes: enc_pdf,
        }]);
        assert!(!res.ready_for_submission);
        assert!(res.files[0].encrypted);
        assert!(
            res.files[0]
                .findings
                .iter()
                .any(|f| f.code == "encrypted_pdf")
        );
        assert!(
            res.files[0]
                .findings
                .iter()
                .any(|f| f.code == "invalid_filename_chars")
        );
    }

    #[test]
    fn detects_encrypted_zip_entry_and_duplicate_names() {
        let mut fake_enc_zip = Vec::new();
        fake_enc_zip.extend_from_slice(b"PK\x03\x04");
        fake_enc_zip.extend_from_slice(&[20, 0]); // version
        fake_enc_zip.extend_from_slice(&[0x01, 0x00]); // general purpose bit 0 = encrypted
        fake_enc_zip.extend_from_slice(&[0u8; 22]);

        let res = preflight_egov_package(&[
            EgovPreflightInput {
                filename: "archive.zip",
                bytes: &fake_enc_zip,
            },
            EgovPreflightInput {
                filename: "Archive.ZIP",
                bytes: b"<?xml version=\"1.0\"?><a/>",
            },
        ]);
        assert!(!res.ready_for_submission);
        assert!(
            res.files[0]
                .findings
                .iter()
                .any(|f| f.code == "encrypted_zip_entry")
        );
        assert!(
            res.package_findings
                .iter()
                .any(|f| f.code == "duplicate_filename")
        );
    }
}
