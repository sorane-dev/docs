// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Two-document comparison (新旧チェック):
//! - Cell-level & formula diff for `.xlsx` workbooks.
//! - Line/paragraph LCS diff + 新旧対照表 (side-by-side Markdown) for `.docx`,
//!   `.pptx`, `.pdf`, `.jtd`, `.md`, `.csv`, and `.txt`.

use std::collections::{BTreeMap, BTreeSet};

use ibis_doc_model::CellValue;
use ibis_doc_model::sheet::Sheet;
use ibis_doc_model::sheet_calc::sheet_of_slide;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct CellDiff {
    pub sheet: String,
    pub cell: String,
    pub kind: String,
    pub before_value: String,
    pub after_value: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub before_formula: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub after_formula: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct XlsxDiffReport {
    pub added_sheets: Vec<String>,
    pub removed_sheets: Vec<String>,
    pub cell_diffs: Vec<CellDiff>,
    pub total_changes: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct LineDiffItem {
    /// `"added"`, `"removed"`, or `"unchanged"`.
    pub kind: String,
    pub before_line: Option<usize>,
    pub after_line: Option<usize>,
    pub text: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct TextDiffReport {
    pub added_lines: usize,
    pub removed_lines: usize,
    pub unchanged_lines: usize,
    pub hunks: Vec<LineDiffItem>,
    pub shinkyu_markdown: String,
}

fn col_name(mut col: u32) -> String {
    let mut out = Vec::new();
    loop {
        out.push((b'A' + (col % 26) as u8) as char);
        if col < 26 {
            break;
        }
        col = col / 26 - 1;
    }
    out.into_iter().rev().collect()
}

fn format_cell(sheet: &Sheet, row: u32, col: u32) -> (String, Option<String>) {
    let Some(cell) = sheet.cell(row, col) else {
        return (String::new(), None);
    };
    let val = match &cell.value {
        CellValue::Empty => String::new(),
        CellValue::Text(s) => s.clone(),
        CellValue::Number(n) => {
            if n.fract() == 0.0 && n.abs() < 1e15 {
                format!("{}", *n as i64)
            } else {
                n.to_string()
            }
        }
        CellValue::Bool(b) => b.to_string(),
        CellValue::Error(e) => format!("{e:?}"),
    };
    (val, cell.formula.clone())
}

fn collect_sheets(pres: &ibis_doc_model::Presentation) -> BTreeMap<String, &Sheet> {
    let mut map = BTreeMap::new();
    for (idx, slide) in pres.slides.iter().enumerate() {
        if let Some(sheet) = sheet_of_slide(slide) {
            let name = slide
                .name
                .clone()
                .unwrap_or_else(|| format!("Sheet{}", idx + 1));
            map.insert(name, sheet.as_ref());
        }
    }
    map
}

/// Compare two `.xlsx` workbooks cell-by-cell (values and formulas).
pub fn diff_xlsx(before_bytes: &[u8], after_bytes: &[u8]) -> Result<XlsxDiffReport, String> {
    let before_pres = crate::read_xlsx(before_bytes).map_err(|e| e.to_string())?;
    let after_pres = crate::read_xlsx(after_bytes).map_err(|e| e.to_string())?;

    let before_sheets = collect_sheets(&before_pres);
    let after_sheets = collect_sheets(&after_pres);

    let mut report = XlsxDiffReport::default();

    for name in after_sheets.keys() {
        if !before_sheets.contains_key(name) {
            report.added_sheets.push(name.clone());
        }
    }
    for name in before_sheets.keys() {
        if !after_sheets.contains_key(name) {
            report.removed_sheets.push(name.clone());
        }
    }

    for (name, b_sheet) in &before_sheets {
        let Some(a_sheet) = after_sheets.get(name) else {
            continue;
        };
        let mut coords: BTreeSet<(u32, u32)> = BTreeSet::new();
        for c in b_sheet.cells.iter() {
            coords.insert((c.row, c.column));
        }
        for c in a_sheet.cells.iter() {
            coords.insert((c.row, c.column));
        }

        for (r, c) in coords {
            let (bv, bf) = format_cell(b_sheet, r, c);
            let (av, af) = format_cell(a_sheet, r, c);
            if bv == av && bf == af {
                continue;
            }
            let kind = if bv.is_empty() && bf.is_none() {
                "added"
            } else if av.is_empty() && af.is_none() {
                "removed"
            } else {
                "modified"
            };
            report.cell_diffs.push(CellDiff {
                sheet: name.clone(),
                cell: format!("{}{}", col_name(c), r + 1),
                kind: kind.to_string(),
                before_value: bv,
                after_value: av,
                before_formula: bf,
                after_formula: af,
            });
        }
    }

    report.total_changes =
        report.added_sheets.len() + report.removed_sheets.len() + report.cell_diffs.len();
    Ok(report)
}

/// Compute an LCS line-level diff and a side-by-side 新旧対照表 Markdown table.
pub fn diff_text_lines(before: &str, after: &str) -> TextDiffReport {
    let a: Vec<&str> = before.lines().collect();
    let b: Vec<&str> = after.lines().collect();
    let m = a.len();
    let n = b.len();

    // DP table for LCS lengths
    let mut dp = vec![vec![0usize; n + 1]; m + 1];
    for i in (0..m).rev() {
        for j in (0..n).rev() {
            if a[i] == b[j] {
                dp[i][j] = dp[i + 1][j + 1] + 1;
            } else {
                dp[i][j] = dp[i + 1][j].max(dp[i][j + 1]);
            }
        }
    }

    let mut report = TextDiffReport::default();
    let mut i = 0usize;
    let mut j = 0usize;
    let mut md = String::from("| 旧 (Before) | 新 (After) |\n| --- | --- |\n");

    let esc = |s: &str| s.replace('|', "\\|");

    while i < m || j < n {
        if i < m && j < n && a[i] == b[j] {
            report.unchanged_lines += 1;
            report.hunks.push(LineDiffItem {
                kind: "unchanged".to_string(),
                before_line: Some(i + 1),
                after_line: Some(j + 1),
                text: a[i].to_string(),
            });
            i += 1;
            j += 1;
        } else if i < m && (j == n || dp[i + 1][j] >= dp[i][j + 1]) {
            report.removed_lines += 1;
            report.hunks.push(LineDiffItem {
                kind: "removed".to_string(),
                before_line: Some(i + 1),
                after_line: None,
                text: a[i].to_string(),
            });
            md.push_str(&format!("| ~~{}~~ | |\n", esc(a[i])));
            i += 1;
        } else if j < n {
            report.added_lines += 1;
            report.hunks.push(LineDiffItem {
                kind: "added".to_string(),
                before_line: None,
                after_line: Some(j + 1),
                text: b[j].to_string(),
            });
            md.push_str(&format!("| | **{}** |\n", esc(b[j])));
            j += 1;
        }
    }

    report.shinkyu_markdown = md;
    report
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::consolidate::table_to_xlsx_bytes;

    #[test]
    fn diff_xlsx_detects_modified_and_added_cells() {
        let b = table_to_xlsx_bytes(
            &[vec!["項目".into(), "金額".into()], vec!["旅費".into(), "1000".into()]],
            "予算",
        )
        .unwrap();
        let a = table_to_xlsx_bytes(
            &[
                vec!["項目".into(), "金額".into()],
                vec!["旅費".into(), "1500".into()],
                vec!["備品".into(), "2000".into()],
            ],
            "予算",
        )
        .unwrap();

        let rep = diff_xlsx(&b, &a).unwrap();
        assert_eq!(rep.total_changes, 3);
        assert!(rep.cell_diffs.iter().any(|d| d.cell == "B2" && d.before_value == "1000" && d.after_value == "1500"));
        assert!(rep.cell_diffs.iter().any(|d| d.cell == "A3" && d.kind == "added"));
    }

    #[test]
    fn diff_text_lines_generates_shinkyu_markdown() {
        let rep = diff_text_lines("第1条 旧規定\n第2条 共通", "第1条 新規定\n第2条 共通\n第3条 追加");
        assert_eq!(rep.removed_lines, 1);
        assert_eq!(rep.added_lines, 2);
        assert_eq!(rep.unchanged_lines, 1);
        assert!(rep.shinkyu_markdown.contains("~~第1条 旧規定~~"));
        assert!(rep.shinkyu_markdown.contains("**第1条 新規定**"));
    }
}
