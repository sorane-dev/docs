// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! MCP / doc-service tool for comparing two documents (新旧チェック):
//! cell/formula diff for `.xlsx` and LCS line diff + 新旧対照表 Markdown for
//! `.docx`, `.pptx`, `.pdf`, `.jtd`, `.md`, `.csv`, and `.txt`.

use std::fs;

use ibis_formats::doc_diff::{diff_text_lines, diff_xlsx};
use ibis_formats::extract::extract_to_markdown;
use serde_json::{Value, json};

use crate::catalog::{Access, Tool, object, string};
use crate::paths;
use crate::service::Args;
use crate::{Service, ToolError};

const COMPARABLE_EXTS: &[&str] = &[
    "xlsx", "docx", "pptx", "pdf", "jtd", "oas", "oa2", "xdw", "md", "markdown", "txt", "csv",
];

fn extract_text_for_diff(ext: &str, bytes: &[u8]) -> Result<String, ToolError> {
    if matches!(ext, "md" | "markdown" | "txt" | "csv") {
        return Ok(String::from_utf8_lossy(bytes).into_owned());
    }
    let extracted = extract_to_markdown(Some(ext), bytes)
        .map_err(|e| ToolError::invalid(format!("extract failed for .{ext}: {e}")))?;
    Ok(extracted.markdown)
}

fn compare_docs(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let before_path = paths::resolve(
        &service.allow_dirs,
        args.str_arg("before_path")?,
        COMPARABLE_EXTS,
        true,
    )?;
    let after_path = paths::resolve(
        &service.allow_dirs,
        args.str_arg("after_path")?,
        COMPARABLE_EXTS,
        true,
    )?;

    let before_bytes = fs::read(&before_path)
        .map_err(|e| ToolError::invalid(format!("{}: {e}", before_path.display())))?;
    let after_bytes = fs::read(&after_path)
        .map_err(|e| ToolError::invalid(format!("{}: {e}", after_path.display())))?;

    let b_ext = before_path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let a_ext = after_path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    if b_ext == "xlsx" && a_ext == "xlsx" {
        let report = diff_xlsx(&before_bytes, &after_bytes).map_err(ToolError::invalid)?;
        return Ok(json!({
            "mode": "xlsx_cells",
            "before_path": before_path.display().to_string(),
            "after_path": after_path.display().to_string(),
            "report": report,
        }));
    }

    let b_text = extract_text_for_diff(&b_ext, &before_bytes)?;
    let a_text = extract_text_for_diff(&a_ext, &after_bytes)?;
    let report = diff_text_lines(&b_text, &a_text);

    Ok(json!({
        "mode": "text_lines",
        "before_path": before_path.display().to_string(),
        "after_path": after_path.display().to_string(),
        "report": report,
    }))
}

pub(crate) fn tools() -> Vec<Tool> {
    vec![Tool {
        name: "doc_compare",
        description: "Compare two documents (before_path vs after_path): cell-by-cell value & formula diff for .xlsx, or LCS line diff + side-by-side 新旧対照表 Markdown for .docx, .pptx, .pdf, .jtd, .md, .csv, and .txt.",
        access: Access::Read,
        returns_content: true,
        schema: &|| {
            object(
                &[
                    ("before_path", string("Path to the older/original document.")),
                    ("after_path", string("Path to the newer/revised document.")),
                ],
                &["before_path", "after_path"],
            )
        },
        run: compare_docs,
    }]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Limits;
    use ibis_formats::consolidate::table_to_xlsx_bytes;

    #[test]
    fn tools_diff_compares_xlsx_and_text() {
        let dir = tempfile::tempdir().unwrap();
        let b_xlsx = dir.path().join("old.xlsx");
        let a_xlsx = dir.path().join("new.xlsx");
        fs::write(&b_xlsx, table_to_xlsx_bytes(&[vec!["A".into()], vec!["10".into()]], "S1").unwrap()).unwrap();
        fs::write(&a_xlsx, table_to_xlsx_bytes(&[vec!["A".into()], vec!["20".into()]], "S1").unwrap()).unwrap();

        let mut svc = Service::new(&[dir.path().to_path_buf()], false, Limits::default());
        let res = compare_docs(
            &mut svc,
            &json!({"before_path": b_xlsx.to_str().unwrap(), "after_path": a_xlsx.to_str().unwrap()}),
        )
        .unwrap();
        assert_eq!(res["mode"], "xlsx_cells");
        assert_eq!(res["report"]["total_changes"], 1);
    }
}
