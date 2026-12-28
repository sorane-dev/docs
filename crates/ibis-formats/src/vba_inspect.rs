// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Static inspection of VBA macros (`vbaProject.bin` inside `.xlsm`, `.docm`,
//! `.pptm`) to help M365 -> Google Workspace migrants understand what legacy
//! macros do, flag Windows-only/risky APIs, and suggest native alternatives.

use ibis_ooxml::package::Package;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct VbaModuleInfo {
    pub name: String,
    pub lines: usize,
    pub source_code: String,
    pub risk_flags: Vec<String>,
    pub detected_patterns: Vec<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct VbaInspectionReport {
    pub has_vba: bool,
    pub vba_part: Option<String>,
    pub module_count: usize,
    pub modules: Vec<VbaModuleInfo>,
    pub migration_suggestions: Vec<String>,
}

fn analyze_vba_source(src: &str) -> (Vec<String>, Vec<String>, Vec<String>) {
    let lower = src.to_ascii_lowercase();
    let mut risks = Vec::new();
    let mut patterns = Vec::new();
    let mut suggestions = Vec::new();

    let risk_checks = [
        ("Declare Function / Win32 API", &["declare ptrsafe function", "declare function"][..]),
        ("Shell / External Process", &["shell(", "wscript.shell", "shell.application"][..]),
        ("Network / HTTP Request", &["xmlhttp", "winhttp", "urldownloadtofile", "msxml2."][..]),
        ("File System Write / Delete", &["open ", "kill ", "filesystemobject", "createtextfile"][..]),
        ("ActiveX / COM Automation", &["createobject(", "getobject("][..]),
    ];
    for (label, needles) in risk_checks {
        if needles.iter().any(|n| lower.contains(n)) {
            risks.push(label.to_string());
        }
    }

    if lower.contains("exportasfixedformat") || lower.contains("printout") {
        patterns.push("PDF Export / Print Automation".to_string());
        suggestions.push(
            "PDF出力・印刷自動化: soraneDocs の PDF 書き出しや `pdf_split` / `pdf_merge` で代替可能です。"
                .to_string(),
        );
    }
    if lower.contains("xlcsv") || (lower.contains("open ") && lower.contains("for output")) || lower.contains("adodb.stream") {
        patterns.push("CSV Export / Encoding Handling".to_string());
        suggestions.push(
            "CSV出力・文字コード変換: soraneDocs の文字コード保持 CSV 上書き保存や `xlsx_consolidate_tables` で代替可能です。"
                .to_string(),
        );
    }
    if lower.contains("dir(") || lower.contains("workbooks.open") || lower.contains("filedialog") {
        patterns.push("Multi-file Consolidation / Folder Scan".to_string());
        suggestions.push(
            "複数ファイル一括集計: `xlsx_consolidate_tables` / `xlsx_consolidate_forms` または Power Query / SQLite 連携で代替可能です。"
                .to_string(),
        );
    }
    if lower.contains("ggge") || src.contains("令和") || src.contains("平成") {
        patterns.push("Japanese Wareki Conversion".to_string());
        suggestions.push(
            "和暦変換: 差し込み印刷の `|wareki` フィルタやスプレッドシート関数で代替可能です。"
                .to_string(),
        );
    }
    if lower.contains("word.application") || lower.contains("mailmerge") {
        patterns.push("Word / Mail Merge Automation".to_string());
        suggestions.push(
            "Word 差し込み印刷連携: `docx_mail_merge`（CSV/XLSX × DOCX テンプレート）で代替可能です。"
                .to_string(),
        );
    }
    if lower.contains("outlook.application") {
        patterns.push("Outlook Email Automation".to_string());
        suggestions.push(
            "Outlook 連携: M365 依存のため、Gmail / Google Workspace またはゼロ知識 Delivery への移行が必要です。"
                .to_string(),
        );
    }
    if lower.contains("msgbox") || lower.contains("inputbox") || lower.contains("userform") {
        patterns.push("Interactive UI (MsgBox / UserForm)".to_string());
    }

    (risks, patterns, suggestions)
}

/// Inspect a raw `vbaProject.bin` CFB blob.
#[cfg(not(feature = "vba"))]
pub fn inspect_vba_project_bytes(_vba_bytes: &[u8]) -> Result<VbaInspectionReport, String> {
    Err("VBA project inspection is disabled (enable `vba` feature)".to_string())
}

/// Inspect a raw `vbaProject.bin` CFB blob.
#[cfg(feature = "vba")]
pub fn inspect_vba_project_bytes(vba_bytes: &[u8]) -> Result<VbaInspectionReport, String> {
    let project = ovba::open_project(vba_bytes.to_vec())
        .map_err(|e| format!("failed to parse vbaProject.bin: {e:?}"))?;

    let mut report = VbaInspectionReport {
        has_vba: true,
        vba_part: Some("vbaProject.bin".to_string()),
        ..Default::default()
    };

    let mut all_suggestions = std::collections::BTreeSet::new();
    for module in &project.modules {
        let src_bytes = project
            .module_source_raw(&module.name)
            .map_err(|e| format!("failed to read module {}: {e:?}", module.name))?;
        let source_code = crate::format_util::decode_text_auto(&src_bytes);
        let (risk_flags, detected_patterns, suggestions) = analyze_vba_source(&source_code);
        for s in suggestions {
            all_suggestions.insert(s);
        }
        report.modules.push(VbaModuleInfo {
            name: module.name.clone(),
            lines: source_code.lines().count(),
            source_code,
            risk_flags,
            detected_patterns,
        });
    }

    report.module_count = report.modules.len();
    report.migration_suggestions = all_suggestions.into_iter().collect();
    Ok(report)
}

/// Inspect an OOXML macro-enabled file (`.xlsm`, `.docm`, `.pptm`) for VBA macros.
pub fn inspect_ooxml_vba(bytes: &[u8]) -> Result<VbaInspectionReport, String> {
    let pkg = Package::open(bytes.to_vec()).map_err(|e| e.to_string())?;
    let vba_part = pkg
        .names()
        .find(|n| n.ends_with("vbaProject.bin"))
        .map(str::to_string);
    let Some(part_name) = vba_part else {
        return Ok(VbaInspectionReport::default());
    };
    let vba_bytes = pkg.read(&part_name).map_err(|e| e.to_string())?;
    let mut report = inspect_vba_project_bytes(&vba_bytes)?;
    report.vba_part = Some(part_name);
    Ok(report)
}

/// Inspect an `.mdbx` OPC package (`access/design.json` `vba_modules`) for Microsoft Access VBA macros.
pub fn inspect_mdbx_vba(mdbx_bytes: &[u8]) -> Result<VbaInspectionReport, String> {
    let Some(design) = crate::mdbx::read_mdbx_design_json(mdbx_bytes)? else {
        return Ok(VbaInspectionReport::default());
    };
    let Some(mods) = design.get("vba_modules").and_then(|v| v.as_array()) else {
        return Ok(VbaInspectionReport::default());
    };
    if mods.is_empty() {
        return Ok(VbaInspectionReport::default());
    }

    let mut report = VbaInspectionReport {
        has_vba: true,
        vba_part: Some("access/design.json".to_string()),
        ..Default::default()
    };
    let mut all_suggestions = std::collections::BTreeSet::new();
    for m in mods {
        let name = m
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("Module")
            .to_string();
        let source_code = m
            .get("source")
            .or_else(|| m.get("code"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let (risk_flags, mut detected_patterns, suggestions) = analyze_vba_source(&source_code);
        let lower = source_code.to_ascii_lowercase();
        if lower.contains("option compare database") {
            detected_patterns.push("Access Option Compare Database".to_string());
        }
        if lower.contains("adodb.") || lower.contains("currentproject.connection") || lower.contains("currentdb") {
            detected_patterns.push("Access ADODB/DAO Data Access".to_string());
        }
        if lower.contains("dlookup(") || lower.contains("dcount(") || lower.contains("docmd.") {
            detected_patterns.push("Access Domain Functions / DoCmd".to_string());
        }
        for s in suggestions {
            all_suggestions.insert(s);
        }
        report.modules.push(VbaModuleInfo {
            name,
            lines: source_code.lines().count(),
            source_code,
            risk_flags,
            detected_patterns,
        });
    }
    report.module_count = report.modules.len();
    report.migration_suggestions = all_suggestions.into_iter().collect();
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn analyzes_common_municipal_vba_patterns() {
        let sample = r#"
Sub ExportDeptReports()
    Dim f As String
    f = Dir("C:\reports\*.xlsx")
    ActiveSheet.ExportAsFixedFormat Type:=xlTypePDF, Filename:="out.pdf"
    MsgBox Format(Date, "ggge年m月d日")
End Sub
"#;
        let (risks, patterns, suggestions) = analyze_vba_source(sample);
        assert!(risks.is_empty());
        assert!(patterns.iter().any(|p| p.contains("PDF Export")));
        assert!(patterns.iter().any(|p| p.contains("Multi-file")));
        assert!(patterns.iter().any(|p| p.contains("Wareki")));
        assert!(suggestions.len() >= 3);
    }

    #[test]
    fn inspects_mdbx_access_vba_modules() {
        let design = serde_json::json!({
            "vba_modules": [{
                "name": "SearchMod",
                "module_type": "Standard",
                "source": "Option Compare Database\nPublic Function Lookup()\n    Lookup = DLookup(\"a\", \"t\")\nEnd Function\n"
            }]
        });
        let mdbx = crate::mdbx::build_mdbx_bytes(b"SQLite format 3\0", Some(&design), "access", &["t".to_string()])
            .expect("build synthetic mdbx");
        let report = inspect_mdbx_vba(&mdbx).expect("inspect mdbx");
        assert!(report.has_vba);
        assert_eq!(report.vba_part.as_deref(), Some("access/design.json"));
        assert_eq!(report.module_count, 1);
        assert!(report.modules[0].detected_patterns.iter().any(|p| p.contains("Option Compare Database")));
        assert!(report.modules[0].detected_patterns.iter().any(|p| p.contains("DoCmd")));
    }
}

