// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! MCP / doc-service tools for software specifications, international standards
//! (ISO/IEC, IETF xml2rfc v3, ITU-T), and municipal FAQ dataset workflows.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use ibis_formats::markdown::faq_dataset::{
    FaqRecord, export_faq_dataset_xlsx, export_faq_handbook_markdown, export_faq_schema_org_jsonld,
    export_faq_search_index_json, import_faq_dataset_xlsx, lint_faq_dataset, merge_faq_records,
    parse_faq_markdown, serialize_faq_markdown,
};
use ibis_formats::markdown::standards::{
    BallotComment, diagnose_standards_document, export_ietf_xml2rfc_v3,
    export_iso_ballot_comments_xlsx, import_iso_ballot_comments_xlsx,
};
use ibis_formats::markdown::{
    diagnose_markdown_specification, export_markdown_spec_redline_docx,
};
use serde_json::{Value, json};

use crate::catalog::{Access, Tool, object, string};
use crate::paths;
use crate::service::Args;
use crate::{Service, ToolError};

const MD_EXTS: &[&str] = &["md", "markdown"];

fn spec_diagnose(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let mode = args.opt_str("mode")?.unwrap_or("all");
    let (markdown, base_dir, source_label): (String, Option<PathBuf>, String) =
        if let Some(p) = args.opt_str("path")? {
            let real = paths::resolve(&service.allow_dirs, p, MD_EXTS, true)?;
            let text = fs::read_to_string(&real)
                .map_err(|e| ToolError::invalid(format!("{}: {e}", real.display())))?;
            let parent = real.parent().map(Path::to_path_buf);
            (text, parent, real.display().to_string())
        } else if let Some(raw) = args.opt_str("markdown")? {
            (raw.to_owned(), None, "<inline>".to_owned())
        } else {
            return Err(ToolError::invalid(
                "either 'path' or 'markdown' must be provided",
            ));
        };

    let run_spec = matches!(mode, "all" | "spec");
    let run_standards = matches!(mode, "all" | "standards");
    if !run_spec && !run_standards {
        return Err(ToolError::invalid(format!(
            "unsupported mode '{mode}' (expected all, spec, or standards)"
        )));
    }

    let spec_report = run_spec
        .then(|| diagnose_markdown_specification(&markdown, base_dir.as_deref(), None));
    let standards_report = run_standards.then(|| diagnose_standards_document(&markdown));

    let total_diagnostics = spec_report.as_ref().map_or(0, |r| r.diagnostics.len())
        + standards_report.as_ref().map_or(0, |r| r.diagnostics.len());

    Ok(json!({
        "source": source_label,
        "mode": mode,
        "total_diagnostics": total_diagnostics,
        "spec": spec_report,
        "standards": standards_report,
    }))
}

fn spec_export_redline_docx(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let before_path =
        paths::resolve(&service.allow_dirs, args.str_arg("before_path")?, MD_EXTS, true)?;
    let after_path =
        paths::resolve(&service.allow_dirs, args.str_arg("after_path")?, MD_EXTS, true)?;
    let output_path = paths::resolve(
        &service.allow_dirs,
        args.str_arg("output_path")?,
        &["docx"],
        false,
    )?;
    let author = args.opt_str("author")?.unwrap_or("soraneDocs");
    let date_iso = args.opt_str("date")?.unwrap_or("2026-01-01T00:00:00Z");

    let original_md = fs::read_to_string(&before_path)
        .map_err(|e| ToolError::invalid(format!("{}: {e}", before_path.display())))?;
    let revised_md = fs::read_to_string(&after_path)
        .map_err(|e| ToolError::invalid(format!("{}: {e}", after_path.display())))?;

    let docx_bytes = export_markdown_spec_redline_docx(
        &original_md,
        &revised_md,
        author,
        date_iso,
        after_path.parent(),
    )
    .map_err(|e| ToolError::invalid(format!("redline DOCX export failed: {e}")))?;

    fs::write(&output_path, &docx_bytes)
        .map_err(|e| ToolError::new("internal", format!("{}: {e}", output_path.display())))?;

    Ok(json!({
        "before_path": before_path.display().to_string(),
        "after_path": after_path.display().to_string(),
        "written": output_path.display().to_string(),
        "bytes": docx_bytes.len(),
        "author": author,
        "date": date_iso,
    }))
}

fn standards_export_xml2rfc(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let input_path =
        paths::resolve(&service.allow_dirs, args.str_arg("input_path")?, MD_EXTS, true)?;
    let output_path = paths::resolve(
        &service.allow_dirs,
        args.str_arg("output_path")?,
        &["xml"],
        false,
    )?;

    let markdown = fs::read_to_string(&input_path)
        .map_err(|e| ToolError::invalid(format!("{}: {e}", input_path.display())))?;
    let xml = export_ietf_xml2rfc_v3(&markdown)
        .map_err(|e| ToolError::invalid(format!("xml2rfc v3 export failed: {e}")))?;

    fs::write(&output_path, xml.as_bytes())
        .map_err(|e| ToolError::new("internal", format!("{}: {e}", output_path.display())))?;

    Ok(json!({
        "input_path": input_path.display().to_string(),
        "written": output_path.display().to_string(),
        "bytes": xml.len(),
    }))
}

fn standards_ballot_import_xlsx(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let xlsx_path = paths::resolve(
        &service.allow_dirs,
        args.str_arg("xlsx_path")?,
        &["xlsx"],
        true,
    )?;
    let bytes = fs::read(&xlsx_path)
        .map_err(|e| ToolError::invalid(format!("{}: {e}", xlsx_path.display())))?;
    let comments = import_iso_ballot_comments_xlsx(&bytes)
        .map_err(|e| ToolError::invalid(format!("ballot XLSX import failed: {e}")))?;

    Ok(json!({
        "xlsx_path": xlsx_path.display().to_string(),
        "count": comments.len(),
        "comments": comments,
    }))
}

fn standards_ballot_export_xlsx(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let output_path = paths::resolve(
        &service.allow_dirs,
        args.str_arg("output_path")?,
        &["xlsx"],
        false,
    )?;
    let type_filter = args.opt_str("type_filter")?;
    let raw_comments = args
        .get("comments")
        .ok_or_else(|| ToolError::invalid("missing required argument 'comments'"))?;
    let comments: Vec<BallotComment> = serde_json::from_value(raw_comments.clone())
        .map_err(|e| ToolError::invalid(format!("invalid 'comments' array: {e}")))?;

    let xlsx_bytes = export_iso_ballot_comments_xlsx(&comments, type_filter)
        .map_err(|e| ToolError::invalid(format!("ballot XLSX export failed: {e}")))?;
    fs::write(&output_path, &xlsx_bytes)
        .map_err(|e| ToolError::new("internal", format!("{}: {e}", output_path.display())))?;

    Ok(json!({
        "written": output_path.display().to_string(),
        "bytes": xlsx_bytes.len(),
        "input_count": comments.len(),
        "type_filter": type_filter,
    }))
}

fn collect_faq_files_recursive(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), ToolError> {
    let entries = fs::read_dir(dir)
        .map_err(|e| ToolError::invalid(format!("{}: {e}", dir.display())))?;
    for entry in entries {
        let entry = entry.map_err(|e| ToolError::invalid(format!("{}: {e}", dir.display())))?;
        let path = entry.path();
        if path.is_dir() {
            collect_faq_files_recursive(&path, out)?;
        } else if path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("md") || e.eq_ignore_ascii_case("markdown"))
        {
            out.push(path);
        }
    }
    Ok(())
}

fn load_faq_vault(vault_dir: &Path) -> Result<(Vec<FaqRecord>, BTreeMap<String, PathBuf>), ToolError> {
    let mut files = Vec::new();
    collect_faq_files_recursive(vault_dir, &mut files)?;
    files.sort();
    let mut records = Vec::new();
    let mut paths_by_id = BTreeMap::new();
    for file in files {
        let text = fs::read_to_string(&file)
            .map_err(|e| ToolError::invalid(format!("{}: {e}", file.display())))?;
        if let Some(rec) = parse_faq_markdown(&text) {
            paths_by_id.insert(rec.faq_id.clone(), file);
            records.push(rec);
        }
    }
    Ok((records, paths_by_id))
}

fn sanitize_path_segment(raw: &str) -> String {
    let cleaned: String = raw
        .trim()
        .chars()
        .map(|c| {
            if matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                '_'
            } else {
                c
            }
        })
        .collect();
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
        "faq".to_owned()
    } else {
        cleaned
    }
}

fn faq_lint(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let today = args.opt_str("today")?.unwrap_or("2026-12-08");
    let (records, source_label): (Vec<FaqRecord>, String) =
        if let Some(vault_raw) = args.opt_str("vault_dir")? {
            let dir = paths::resolve_output_dir(&service.allow_dirs, vault_raw)?;
            if !dir.is_dir() {
                return Err(ToolError::new("file_not_found", vault_raw.to_owned()));
            }
            let (recs, _) = load_faq_vault(&dir)?;
            (recs, dir.display().to_string())
        } else if let Some(xlsx_raw) = args.opt_str("xlsx_path")? {
            let xlsx = paths::resolve(&service.allow_dirs, xlsx_raw, &["xlsx"], true)?;
            let bytes = fs::read(&xlsx)
                .map_err(|e| ToolError::invalid(format!("{}: {e}", xlsx.display())))?;
            let recs = import_faq_dataset_xlsx(&bytes)
                .map_err(|e| ToolError::invalid(format!("FAQ XLSX import failed: {e}")))?;
            (recs, xlsx.display().to_string())
        } else {
            return Err(ToolError::invalid(
                "either 'vault_dir' or 'xlsx_path' must be provided",
            ));
        };

    let issues = lint_faq_dataset(&records, today);
    Ok(json!({
        "source": source_label,
        "today": today,
        "record_count": records.len(),
        "issue_count": issues.len(),
        "issues": issues,
    }))
}

fn faq_sync(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let mode = args.str_arg("mode")?;
    let vault_raw = args.str_arg("vault_dir")?;
    let vault_dir = paths::resolve_output_dir(&service.allow_dirs, vault_raw)?;

    match mode {
        "export_xlsx" => {
            if !vault_dir.is_dir() {
                return Err(ToolError::new("file_not_found", vault_raw.to_owned()));
            }
            let out_xlsx = paths::resolve(
                &service.allow_dirs,
                args.str_arg("output_xlsx_path")?,
                &["xlsx"],
                false,
            )?;
            let (records, _) = load_faq_vault(&vault_dir)?;
            let dept_filter = args.opt_str("department_filter")?;
            let xlsx_bytes = export_faq_dataset_xlsx(&records, dept_filter)
                .map_err(|e| ToolError::invalid(format!("FAQ XLSX export failed: {e}")))?;
            fs::write(&out_xlsx, &xlsx_bytes)
                .map_err(|e| ToolError::new("internal", format!("{}: {e}", out_xlsx.display())))?;
            Ok(json!({
                "mode": "export_xlsx",
                "vault_dir": vault_dir.display().to_string(),
                "written": out_xlsx.display().to_string(),
                "record_count": records.len(),
                "bytes": xlsx_bytes.len(),
            }))
        }
        "import_xlsx" => {
            let xlsx_path = paths::resolve(
                &service.allow_dirs,
                args.str_arg("xlsx_path")?,
                &["xlsx"],
                true,
            )?;
            fs::create_dir_all(&vault_dir)
                .map_err(|e| ToolError::new("internal", format!("{}: {e}", vault_dir.display())))?;
            let (existing, existing_paths) = load_faq_vault(&vault_dir)?;
            let bytes = fs::read(&xlsx_path)
                .map_err(|e| ToolError::invalid(format!("{}: {e}", xlsx_path.display())))?;
            let incoming = import_faq_dataset_xlsx(&bytes)
                .map_err(|e| ToolError::invalid(format!("FAQ XLSX import failed: {e}")))?;

            let merged = merge_faq_records(&existing, &incoming);
            let mut written_files = Vec::new();
            for rec in &merged.merged {
                if !merged.added_ids.contains(&rec.faq_id)
                    && !merged.updated_ids.contains(&rec.faq_id)
                {
                    continue;
                }
                let target = if let Some(prev) = existing_paths.get(&rec.faq_id) {
                    prev.clone()
                } else {
                    let filename = format!("{}.md", sanitize_path_segment(&rec.faq_id));
                    vault_dir.join(filename)
                };
                if let Some(parent) = target.parent() {
                    fs::create_dir_all(parent).map_err(|e| {
                        ToolError::new("internal", format!("{}: {e}", parent.display()))
                    })?;
                }
                let md = serialize_faq_markdown(rec);
                fs::write(&target, md.as_bytes()).map_err(|e| {
                    ToolError::new("internal", format!("{}: {e}", target.display()))
                })?;
                written_files.push(target.display().to_string());
            }

            Ok(json!({
                "mode": "import_xlsx",
                "vault_dir": vault_dir.display().to_string(),
                "xlsx_path": xlsx_path.display().to_string(),
                "added_ids": merged.added_ids,
                "updated_ids": merged.updated_ids,
                "unchanged_count": merged.unchanged_ids.len(),
                "written_files": written_files,
            }))
        }
        "export_web" => {
            if !vault_dir.is_dir() {
                return Err(ToolError::new("file_not_found", vault_raw.to_owned()));
            }
            let out_dir_raw = args.str_arg("output_dir")?;
            let out_dir = paths::resolve_output_dir(&service.allow_dirs, out_dir_raw)?;
            fs::create_dir_all(&out_dir)
                .map_err(|e| ToolError::new("internal", format!("{}: {e}", out_dir.display())))?;

            let site_url = args.opt_str("site_url")?.unwrap_or("https://docs.sorane.dev");
            let title = args.opt_str("handbook_title")?.unwrap_or("自治体FAQハンドブック");
            let (records, _) = load_faq_vault(&vault_dir)?;

            let jsonld = export_faq_schema_org_jsonld(&records, site_url);
            let search_json = export_faq_search_index_json(&records);
            let handbook_md = export_faq_handbook_markdown(&records, title);

            let jsonld_path = out_dir.join("faq-schema.jsonld");
            let search_path = out_dir.join("faq-search.json");
            let handbook_path = out_dir.join("faq-handbook.md");

            fs::write(&jsonld_path, jsonld.as_bytes())
                .map_err(|e| ToolError::new("internal", format!("{}: {e}", jsonld_path.display())))?;
            fs::write(&search_path, search_json.as_bytes())
                .map_err(|e| ToolError::new("internal", format!("{}: {e}", search_path.display())))?;
            fs::write(&handbook_path, handbook_md.as_bytes()).map_err(|e| {
                ToolError::new("internal", format!("{}: {e}", handbook_path.display()))
            })?;

            Ok(json!({
                "mode": "export_web",
                "vault_dir": vault_dir.display().to_string(),
                "record_count": records.len(),
                "written_files": [
                    jsonld_path.display().to_string(),
                    search_path.display().to_string(),
                    handbook_path.display().to_string(),
                ],
            }))
        }
        other => Err(ToolError::invalid(format!(
            "unsupported mode '{other}' (expected export_xlsx, import_xlsx, or export_web)"
        ))),
    }
}

pub(crate) fn tools() -> Vec<Tool> {
    vec![
        Tool {
            name: "app_get_spec_diagnostics",
            description: "Run static diagnostics on a software specification or international standard Markdown document (REQ-* traceability, ui-spec <-> browser html ID cross-check, state-table reachability, ISO/IEC/IETF RFC 2119/ITU-T normative linter, undefined [[REF]] checks).",
            access: Access::Read,
            returns_content: true,
            schema: &|| {
                object(
                    &[
                        ("path", string("Readable .md / .markdown file path (mutually exclusive with markdown).")),
                        ("markdown", string("Inline Markdown text to diagnose when path is omitted.")),
                        ("mode", json!({"enum": ["all", "spec", "standards"], "description": "Which linter suite to run (default: all)."})),
                    ],
                    &[],
                )
            },
            run: spec_diagnose,
        },
        Tool {
            name: "app_export_spec_redline_docx",
            description: "Generate a Word (.docx) specification with native Track Changes (<w:ins>/<w:del>) comparing an older Markdown revision against a revised Markdown specification.",
            access: Access::File,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        ("before_path", string("Readable path to the older/original .md specification.")),
                        ("after_path", string("Readable path to the newer/revised .md specification.")),
                        ("output_path", string("Destination .docx path for the Track Changes redline document.")),
                        ("author", string("Optional revision author name (default: 'soraneDocs').")),
                        ("date", string("Optional ISO-8601 revision timestamp (default: '2026-01-01T00:00:00Z').")),
                    ],
                    &["before_path", "after_path", "output_path"],
                )
            },
            run: spec_export_redline_docx,
        },
        Tool {
            name: "app_export_standards_xml2rfc",
            description: "Export a Markdown IETF Internet-Draft / RFC specification to submission-ready xml2rfc v3 XML (with <bcp14>, 72-column ASCII bitfield <artwork>, and normative/informative <references>).",
            access: Access::File,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        ("input_path", string("Readable .md IETF draft path.")),
                        ("output_path", string("Destination .xml path for xml2rfc v3 output.")),
                    ],
                    &["input_path", "output_path"],
                )
            },
            run: standards_export_xml2rfc,
        },
        Tool {
            name: "app_get_standards_ballot_xlsx",
            description: "Import comments from an ISO/IEC Commenting Template (.xlsx) into structured BallotComment JSON records.",
            access: Access::Read,
            returns_content: true,
            schema: &|| {
                object(
                    &[("xlsx_path", string("Readable ISO/IEC Ballot Commenting Template .xlsx path."))],
                    &["xlsx_path"],
                )
            },
            run: standards_ballot_import_xlsx,
        },
        Tool {
            name: "app_export_standards_ballot_xlsx",
            description: "Export structured BallotComment JSON records to an ISO/IEC Commenting Template (.xlsx) file, optionally filtered by comment_type (ge, te, ed).",
            access: Access::File,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        ("output_path", string("Destination .xlsx path.")),
                        ("comments", json!({"type": "array", "description": "Array of BallotComment JSON objects."})),
                        ("type_filter", string("Optional comment_type filter: 'ge', 'te', or 'ed'.")),
                    ],
                    &["output_path", "comments"],
                )
            },
            run: standards_ballot_export_xlsx,
        },
        Tool {
            name: "app_get_faq_lint",
            description: "Validate a sorane-faq/0.1 municipal FAQ Vault directory or standard FAQ .xlsx workbook for missing metadata, duplicate IDs, expired review dates, and incomplete answers.",
            access: Access::Read,
            returns_content: true,
            schema: &|| {
                object(
                    &[
                        ("vault_dir", string("Readable directory containing sorane-faq/0.1 Markdown files.")),
                        ("xlsx_path", string("Readable municipal standard FAQ .xlsx path (alternative to vault_dir).")),
                        ("today", string("Reference ISO date YYYY-MM-DD for expiry checks (default: '2026-12-08').")),
                    ],
                    &[],
                )
            },
            run: faq_lint,
        },
        Tool {
            name: "app_apply_faq_sync",
            description: "Synchronize a sorane-faq/0.1 Markdown Vault with municipal standard Excel (.xlsx) or export soraneSites web bundles (Schema.org FAQPage JSON-LD, search index JSON, handbook Markdown).",
            access: Access::File,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        ("mode", json!({"enum": ["export_xlsx", "import_xlsx", "export_web"], "description": "Sync operation: export Vault to XLSX, ID-merge XLSX into Vault Markdown, or export Web JSON-LD/search/handbook bundle."})),
                        ("vault_dir", string("Path to the sorane-faq/0.1 Markdown Vault directory.")),
                        ("output_xlsx_path", string("Destination .xlsx path (for mode=export_xlsx).")),
                        ("department_filter", string("Optional department name filter (for mode=export_xlsx).")),
                        ("xlsx_path", string("Readable .xlsx path to merge into the Vault (for mode=import_xlsx).")),
                        ("output_dir", string("Destination directory for web outputs (for mode=export_web).")),
                        ("site_url", string("Base URL for Schema.org FAQPage JSON-LD (default: 'https://docs.sorane.dev').")),
                        ("handbook_title", string("Title for generated faq-handbook.md.")),
                    ],
                    &["mode", "vault_dir"],
                )
            },
            run: faq_sync,
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Limits;

    #[test]
    fn spec_standards_and_faq_mcp_tools_end_to_end() {
        let dir = tempfile::tempdir().unwrap();
        let allow = vec![dir.path().canonicalize().unwrap()];
        let mut svc = Service::new(&allow, false, Limits::default());

        // 1. app_get_spec_diagnostics (file)
        let v1_path = dir.path().join("spec-v1.md");
        let v2_path = dir.path().join("spec-v2.md");
        let v1_md = "---\ntitle: Auth Spec\nstandard_body: IETF\ndocname: draft-sorane-auth-00\n---\n\n# 1. Introduction\n\nThe key words \"MUST\", \"MUST NOT\", \"REQUIRED\", \"SHALL\", \"SHALL NOT\", \"SHOULD\", \"SHOULD NOT\", \"RECOMMENDED\", \"NOT RECOMMENDED\", \"MAY\", and \"OPTIONAL\" in this document are to be interpreted as described in BCP 14 [[RFC2119]] [[RFC8174]] when, and only when, they appear in all capitals, as shown here.\n\nThe client MUST verify the signature [[RFC9052]].\n\n# 2. Security Considerations\n\nImplementations MUST validate signatures before processing.\n\n# 3. IANA Considerations\n\nThis document has no IANA actions.\n\n```references\n- id: RFC2119\n  kind: normative\n  title: Key words for use in RFCs to Indicate Requirement Levels\n- id: RFC8174\n  kind: normative\n  title: Ambiguity of Uppercase vs Lowercase in RFC 2119 Key Words\n- id: RFC9052\n  kind: normative\n  title: CBOR Object Signing and Encryption (COSE)\n```\n";
        let v2_md = v1_md.replace("draft-sorane-auth-00", "draft-sorane-auth-01").replace(
            "The client MUST verify the signature [[RFC9052]].",
            "The client MUST verify the signature and timestamp [[RFC9052]].",
        );
        fs::write(&v1_path, v1_md).unwrap();
        fs::write(&v2_path, v2_md).unwrap();

        let diag = svc
            .call(
                "app_get_spec_diagnostics",
                &json!({ "path": v1_path.display().to_string(), "mode": "all" }),
            )
            .expect("app_get_spec_diagnostics succeeds");
        assert_eq!(diag["total_diagnostics"], 0, "unexpected diagnostics: {diag}");

        // 2. app_export_spec_redline_docx
        let redline_path = dir.path().join("spec-redline.docx");
        let redline = svc
            .call(
                "app_export_spec_redline_docx",
                &json!({
                    "before_path": v1_path.display().to_string(),
                    "after_path": v2_path.display().to_string(),
                    "output_path": redline_path.display().to_string(),
                    "author": "Reviewer",
                }),
            )
            .expect("app_export_spec_redline_docx succeeds");
        assert!(redline["bytes"].as_u64().unwrap() > 1000);
        assert!(redline_path.exists());

        // 3. app_export_standards_xml2rfc
        let xml_path = dir.path().join("draft-sorane-auth-01.xml");
        let xml_res = svc
            .call(
                "app_export_standards_xml2rfc",
                &json!({
                    "input_path": v2_path.display().to_string(),
                    "output_path": xml_path.display().to_string(),
                }),
            )
            .expect("app_export_standards_xml2rfc succeeds");
        assert!(xml_res["bytes"].as_u64().unwrap() > 200);
        let xml_text = fs::read_to_string(&xml_path).unwrap();
        assert!(xml_text.contains("<bcp14>MUST</bcp14>"));

        // 4. app_export_standards_ballot_xlsx & app_get_standards_ballot_xlsx round-trip
        let ballot_xlsx = dir.path().join("ballot.xlsx");
        svc.call(
            "app_export_standards_ballot_xlsx",
            &json!({
                "output_path": ballot_xlsx.display().to_string(),
                "comments": [
                    {
                        "comment_id": "JP-001",
                        "mb_nc": "JP",
                        "clause": "5.2",
                        "comment_type": "te",
                        "comment": "Clarify hash algorithm",
                        "proposed_change": "Specify SHA-256",
                        "disposition": "Accepted"
                    }
                ]
            }),
        )
        .expect("ballot export succeeds");

        let imported_ballot = svc
            .call(
                "app_get_standards_ballot_xlsx",
                &json!({ "xlsx_path": ballot_xlsx.display().to_string() }),
            )
            .expect("ballot import succeeds");
        assert_eq!(imported_ballot["count"], 1);
        assert_eq!(imported_ballot["comments"][0]["comment_id"], "JP-001");

        // 5. app_get_faq_lint & app_apply_faq_sync (export_xlsx -> import_xlsx -> export_web)
        let vault_dir = dir.path().join("faq-vault");
        fs::create_dir_all(&vault_dir).unwrap();
        fs::write(
            vault_dir.join("FAQ-001.md"),
            "---\nschema: sorane-faq/0.1\nfaq_id: FAQ-001\ncategory: 住民手続き\nquestion: 転入届の期限はいつまでですか？\ndepartment: 市民課\nupdated: 2026-10-01\nexpires: 2027-03-31\nstatus: published\n---\n\n転入した日から14日以内に届出が必要です。\n",
        )
        .unwrap();

        let lint_res = svc
            .call(
                "app_get_faq_lint",
                &json!({ "vault_dir": vault_dir.display().to_string(), "today": "2026-12-08" }),
            )
            .expect("app_get_faq_lint succeeds");
        assert_eq!(lint_res["record_count"], 1);
        assert_eq!(lint_res["issue_count"], 0);

        let faq_xlsx = dir.path().join("faq.xlsx");
        svc.call(
            "app_apply_faq_sync",
            &json!({
                "mode": "export_xlsx",
                "vault_dir": vault_dir.display().to_string(),
                "output_xlsx_path": faq_xlsx.display().to_string(),
            }),
        )
        .expect("faq export_xlsx succeeds");
        assert!(faq_xlsx.exists());

        let imported_vault = dir.path().join("faq-vault-restored");
        let imp_res = svc
            .call(
                "app_apply_faq_sync",
                &json!({
                    "mode": "import_xlsx",
                    "vault_dir": imported_vault.display().to_string(),
                    "xlsx_path": faq_xlsx.display().to_string(),
                }),
            )
            .expect("faq import_xlsx succeeds");
        assert_eq!(imp_res["added_ids"].as_array().unwrap().len(), 1);
        assert!(imported_vault.join("FAQ-001.md").exists());

        let web_out = dir.path().join("faq-web");
        let web_res = svc
            .call(
                "app_apply_faq_sync",
                &json!({
                    "mode": "export_web",
                    "vault_dir": vault_dir.display().to_string(),
                    "output_dir": web_out.display().to_string(),
                }),
            )
            .expect("faq export_web succeeds");
        assert_eq!(web_res["written_files"].as_array().unwrap().len(), 3);
        assert!(web_out.join("faq-schema.jsonld").exists());
        assert!(web_out.join("faq-search.json").exists());
        assert!(web_out.join("faq-handbook.md").exists());
    }
}
