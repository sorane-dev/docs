// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! MCP / doc-service tool for static VBA macro inspection (`.xlsm`, `.docm`,
//! `.pptm`, `vbaProject.bin`) and M365 -> Google Workspace / soraneDocs
//! migration recommendations.

use std::fs;

use ibis_formats::vba_inspect::{inspect_mdbx_vba, inspect_ooxml_vba, inspect_vba_project_bytes};
use serde_json::Value;

use crate::catalog::{Access, Tool, object, string};
use crate::paths;
use crate::service::Args;
use crate::{Service, ToolError};

fn inspect_vba(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let path = paths::resolve(
        &service.allow_dirs,
        args.str_arg("path")?,
        &["xlsm", "docm", "pptm", "xlsx", "docx", "pptx", "bin", "mdbx"],
        true,
    )?;
    let bytes =
        fs::read(&path).map_err(|e| ToolError::invalid(format!("{}: {e}", path.display())))?;
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    let report = if ext == "bin" {
        inspect_vba_project_bytes(&bytes).map_err(ToolError::invalid)?
    } else if ext == "mdbx" {
        inspect_mdbx_vba(&bytes).map_err(ToolError::invalid)?
    } else {
        inspect_ooxml_vba(&bytes).map_err(ToolError::invalid)?
    };
    serde_json::to_value(report).map_err(|e| ToolError::new("internal", e.to_string()))
}

pub(crate) fn tools() -> Vec<Tool> {
    vec![Tool {
        name: "vba_inspect",
        description: "Statically inspect VBA macros inside .xlsm, .docm, .pptm, .mdbx, or vbaProject.bin: extracts module source code, flags Win32/Shell/network APIs, and suggests soraneDocs / Google Workspace alternatives.",
        access: Access::Read,
        returns_content: true,
        schema: &|| {
            object(
                &[("path", string("Path to a readable .xlsm, .docm, .pptm, .mdbx, or vbaProject.bin file."))],
                &["path"],
            )
        },
        run: inspect_vba,
    }]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Limits;
    use ibis_ooxml::zip::{EntryMeta, Writer};

    #[test]
    fn tools_vba_reports_no_vba_on_plain_xlsx() {
        let dir = tempfile::tempdir().unwrap();
        let xlsx = dir.path().join("plain.xlsx");
        let mut w = Writer::new();
        w.add("[Content_Types].xml", EntryMeta::new(), br#"<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/></Types>"#).unwrap();
        fs::write(&xlsx, w.finish().unwrap()).unwrap();

        let mut svc = Service::new(&[dir.path().to_path_buf()], false, Limits::default());
        let res = inspect_vba(&mut svc, &json_path(&xlsx)).unwrap();
        assert_eq!(res["has_vba"], false);
        assert_eq!(res["module_count"], 0);
    }

    #[test]
    fn tools_vba_inspects_mdbx_access_modules() {
        let dir = tempfile::tempdir().unwrap();
        let mdbx = dir.path().join("sample.mdbx");
        let design = serde_json::json!({
            "vba_modules": [{
                "name": "GlyphSearch",
                "module_type": "Standard",
                "source": "Option Compare Database\nPublic Function FindGlyph()\n    FindGlyph = DLookup(\"g\", \"t\")\nEnd Function\n"
            }]
        });
        let bytes = ibis_formats::mdbx::build_mdbx_bytes(
            b"SQLite format 3\0",
            Some(&design),
            "access",
            &["t".to_string()],
        )
        .unwrap();
        fs::write(&mdbx, bytes).unwrap();

        let mut svc = Service::new(&[dir.path().to_path_buf()], false, Limits::default());
        let res = inspect_vba(&mut svc, &json_path(&mdbx)).unwrap();
        assert_eq!(res["has_vba"], true);
        assert_eq!(res["module_count"], 1);
        assert_eq!(res["modules"][0]["name"], "GlyphSearch");
    }

    fn json_path(p: &std::path::Path) -> Value {
        serde_json::json!({"path": p.to_str().unwrap()})
    }
}
