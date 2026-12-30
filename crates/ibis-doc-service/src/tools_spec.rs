// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! MCP / doc-service tools for software specifications, international standards
//! (ISO/IEC, IETF xml2rfc v3, ITU-T), and municipal FAQ dataset workflows.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use ibis_formats::markdown::academic::{CitationStyle, process_academic_markdown};
use ibis_formats::markdown::faq_dataset::{
    FaqRecord, export_faq_dataset_xlsx, export_faq_handbook_markdown, export_faq_schema_org_jsonld,
    export_faq_search_index_json, import_faq_dataset_xlsx, lint_faq_dataset, merge_faq_records,
    parse_faq_markdown, serialize_faq_markdown,
};
use ibis_formats::markdown::legal_policy::{export_markdown_shinkyu_docx, lint_policy_clauses};
use ibis_formats::markdown::oss_manual::{export_changelog_docx, normalize_markdown_dialects};
use ibis_formats::markdown::reproducible::render_reproducible_markdown;
use ibis_formats::markdown::standards::{
    BallotComment, diagnose_standards_document, export_ietf_xml2rfc_v3,
    export_iso_ballot_comments_xlsx, import_ietf_rfc, import_iso_ballot_comments_xlsx,
};
use ibis_formats::markdown::vault_impact::analyze_vault_impact;
use ibis_formats::markdown::vault_tasks::{collect_vault_tasks, export_vault_tasks_xlsx};
use ibis_formats::markdown::{
    AiMarkdownExportOptions, AiMarkdownOptions, Audience, LintProfile, LlmsOptions,
    PublicationEntry, TypstExportOptions, detect_lint_profile, diagnose_markdown_specification,
    export_ai_markdown_document, export_directory_llms_txt, export_markdown_spec_redline_docx,
    export_markdown_typst, export_markdown_webpub_manifest, fix_markdown_lint,
    lint_markdown_sarif, lint_markdown_with_profile,
};
use serde_json::{Value, json};

use crate::catalog::{Access, Tool, boolean, object, string};
use crate::paths;
use crate::service::Args;
use crate::{Service, ToolError};

const MD_EXTS: &[&str] = &["md", "markdown"];

fn parse_audience_arg(args: &Value) -> Result<Option<Audience>, ToolError> {
    match args.opt_str("audience")? {
        None => Ok(None),
        Some(raw) => match raw.trim().to_ascii_lowercase().as_str() {
            "internal" => Ok(Some(Audience::Internal)),
            "external" | "public" | "client" => Ok(Some(Audience::External)),
            other => Err(ToolError::invalid(format!(
                "unsupported audience '{other}' (expected internal or external)"
            ))),
        },
    }
}

fn parse_targets_arg(args: &Value) -> Result<Vec<String>, ToolError> {
    let Some(val) = args.get("targets").filter(|v| !v.is_null()) else {
        return Ok(Vec::new());
    };
    let arr = val
        .as_array()
        .ok_or_else(|| ToolError::invalid("targets must be an array of strings"))?;
    arr.iter()
        .map(|v| {
            v.as_str()
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
                .ok_or_else(|| ToolError::invalid("each element of targets must be a non-empty string"))
        })
        .collect()
}

fn spec_diagnose(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let mode = args.opt_str("mode")?.unwrap_or("all");
    let explicit_profile = match args.opt_str("lint_profile")? {
        Some(raw) => Some(LintProfile::from_name(raw).ok_or_else(|| {
            ToolError::invalid(format!(
                "unsupported lint_profile '{raw}' (expected gov-accessible, agent-skill, madr, or standards)"
            ))
        })?),
        None => None,
    };
    let fix = args.opt_bool("fix")?.unwrap_or(false);
    let sarif = args.opt_bool("sarif")?.unwrap_or(false);

    let (markdown, base_dir, source_label, file_name): (
        String,
        Option<PathBuf>,
        String,
        Option<String>,
    ) = if let Some(p) = args.opt_str("path")? {
        let real = paths::resolve(&service.allow_dirs, p, MD_EXTS, true)?;
        let text = fs::read_to_string(&real)
            .map_err(|e| ToolError::invalid(format!("{}: {e}", real.display())))?;
        let parent = real.parent().map(Path::to_path_buf);
        let fname = real
            .file_name()
            .and_then(|n| n.to_str())
            .map(str::to_owned);
        (text, parent, real.display().to_string(), fname)
    } else if let Some(raw) = args.opt_str("markdown")? {
        (raw.to_owned(), None, "<inline>".to_owned(), None)
    } else {
        return Err(ToolError::invalid(
            "either 'path' or 'markdown' must be provided",
        ));
    };

    let run_spec = matches!(mode, "all" | "spec");
    let run_standards = matches!(mode, "all" | "standards");
    let run_sorane_mark = mode == "sorane-mark" || explicit_profile.is_some() || fix || sarif;
    if !run_spec && !run_standards && !run_sorane_mark {
        return Err(ToolError::invalid(format!(
            "unsupported mode '{mode}' (expected all, spec, standards, or sorane-mark)"
        )));
    }

    let spec_report = run_spec
        .then(|| diagnose_markdown_specification(&markdown, base_dir.as_deref(), None));
    let standards_report = run_standards.then(|| diagnose_standards_document(&markdown));

    let effective_profile =
        explicit_profile.or_else(|| detect_lint_profile(&markdown, file_name.as_deref()));

    let (sorane_mark_report, applied_fixes, fixed_markdown) = if run_sorane_mark {
        if fix {
            let fixed =
                fix_markdown_lint(&markdown, base_dir.as_deref(), effective_profile)
                    .map_err(|e| ToolError::invalid(format!("sorane-mark lint fix failed: {e}")))?;
            (
                Some(fixed.remaining),
                Some(fixed.applied),
                Some(fixed.source),
            )
        } else {
            let report = lint_markdown_with_profile(
                &markdown,
                base_dir.as_deref(),
                effective_profile,
                true,
            )
            .map_err(|e| ToolError::invalid(format!("sorane-mark lint failed: {e}")))?;
            (Some(report), None, None)
        }
    } else {
        (None, None, None)
    };

    let sarif_report = match (sarif, sorane_mark_report.as_ref()) {
        (true, Some(rep)) => Some(lint_markdown_sarif(&source_label, rep)),
        _ => None,
    };

    let total_diagnostics = spec_report.as_ref().map_or(0, |r| r.diagnostics.len())
        + standards_report.as_ref().map_or(0, |r| r.diagnostics.len())
        + sorane_mark_report.as_ref().map_or(0, |r| r.issues.len());

    let mut out = json!({
        "source": source_label,
        "mode": mode,
        "total_diagnostics": total_diagnostics,
        "spec": spec_report,
        "standards": standards_report,
    });
    if let Some(report) = sorane_mark_report {
        out["sorane_mark"] = json!(report);
        out["lint_profile"] = effective_profile
            .map(|p| json!(p.as_str()))
            .unwrap_or(Value::Null);
    }
    if let Some(applied) = applied_fixes {
        out["applied_fixes"] = json!(applied);
    }
    if let Some(fixed) = fixed_markdown {
        out["fixed_markdown"] = json!(fixed);
    }
    if let Some(sarif_json) = sarif_report {
        out["sarif"] = sarif_json;
    }
    Ok(out)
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

fn export_ietf_rfc_markdown(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let input_path = paths::resolve(
        &service.allow_dirs,
        args.str_arg("input_path")?,
        &["txt", "xml"],
        true,
    )?;
    let output_path = paths::resolve(
        &service.allow_dirs,
        args.str_arg("output_path")?,
        MD_EXTS,
        false,
    )?;

    let raw = fs::read_to_string(&input_path)
        .map_err(|e| ToolError::invalid(format!("{}: {e}", input_path.display())))?;
    let imported = import_ietf_rfc(&raw)
        .map_err(|e| ToolError::invalid(format!("IETF RFC import failed: {e}")))?;

    fs::write(&output_path, imported.markdown.as_bytes())
        .map_err(|e| ToolError::new("internal", format!("{}: {e}", output_path.display())))?;

    let mut written_docx: Option<String> = None;
    let mut docx_bytes_len: Option<usize> = None;
    if let Some(docx_raw) = args.opt_str("output_docx_path")? {
        let docx_path = paths::resolve(&service.allow_dirs, docx_raw, &["docx"], false)?;
        let opened = ibis_formats::markdown::open_markdown(imported.markdown.as_bytes().to_vec())
            .map_err(|e| ToolError::invalid(format!("DOCX render failed: {e}")))?;
        let docx_bytes = opened
            .source
            .save(&opened.presentation, ibis_formats::SaveOptions::default())
            .map_err(|e| ToolError::invalid(format!("DOCX save failed: {e}")))?;
        fs::write(&docx_path, &docx_bytes)
            .map_err(|e| ToolError::new("internal", format!("{}: {e}", docx_path.display())))?;
        docx_bytes_len = Some(docx_bytes.len());
        written_docx = Some(docx_path.display().to_string());
    }

    Ok(json!({
        "input_path": input_path.display().to_string(),
        "source_format": imported.source_format,
        "title": imported.title,
        "docname": imported.docname,
        "diagrams_upgraded": imported.diagrams_upgraded,
        "references_imported": imported.references_imported,
        "sections_imported": imported.sections_imported,
        "written": output_path.display().to_string(),
        "bytes": imported.markdown.len(),
        "written_docx": written_docx,
        "docx_bytes": docx_bytes_len,
    }))
}

fn get_vault_impact(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let vault_raw = args.str_arg("vault_dir")?;
    let vault_dir = paths::resolve_output_dir(&service.allow_dirs, vault_raw)?;
    if !vault_dir.is_dir() {
        return Err(ToolError::new("file_not_found", vault_raw.to_owned()));
    }
    let focus_id = args.opt_str("focus_id")?;

    let mut md_paths = Vec::new();
    collect_faq_files_recursive(&vault_dir, &mut md_paths)?;
    md_paths.sort();

    let mut files = BTreeMap::new();
    for path in md_paths {
        let rel = path
            .strip_prefix(&vault_dir)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        let text = fs::read_to_string(&path)
            .map_err(|e| ToolError::invalid(format!("{}: {e}", path.display())))?;
        files.insert(rel, text);
    }

    let report = analyze_vault_impact(&files, focus_id);
    Ok(json!({
        "vault_dir": vault_dir.display().to_string(),
        "report": report,
    }))
}

fn export_academic_markdown(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let input_path =
        paths::resolve(&service.allow_dirs, args.str_arg("input_path")?, MD_EXTS, true)?;
    let output_path = paths::resolve(
        &service.allow_dirs,
        args.str_arg("output_path")?,
        MD_EXTS,
        false,
    )?;
    let ext_bib = if let Some(bib_raw) = args.opt_str("bibtex_path")? {
        let bib_path = paths::resolve(&service.allow_dirs, bib_raw, &["bib"], true)?;
        Some(
            fs::read_to_string(&bib_path)
                .map_err(|e| ToolError::invalid(format!("{}: {e}", bib_path.display())))?,
        )
    } else {
        None
    };
    let style = args.opt_str("citation_style")?.map(CitationStyle::parse);
    let md = fs::read_to_string(&input_path)
        .map_err(|e| ToolError::invalid(format!("{}: {e}", input_path.display())))?;

    let processed = process_academic_markdown(&md, ext_bib.as_deref(), style);
    fs::write(&output_path, processed.markdown.as_bytes())
        .map_err(|e| ToolError::new("internal", format!("{}: {e}", output_path.display())))?;

    let mut written_docx: Option<String> = None;
    let mut docx_bytes_len: Option<usize> = None;
    if let Some(docx_raw) = args.opt_str("output_docx_path")? {
        let docx_path = paths::resolve(&service.allow_dirs, docx_raw, &["docx"], false)?;
        let opened = ibis_formats::markdown::open_markdown(processed.markdown.as_bytes().to_vec())
            .map_err(|e| ToolError::invalid(format!("DOCX render failed: {e}")))?;
        let docx_bytes = opened
            .source
            .save(&opened.presentation, ibis_formats::SaveOptions::default())
            .map_err(|e| ToolError::invalid(format!("DOCX save failed: {e}")))?;
        fs::write(&docx_path, &docx_bytes)
            .map_err(|e| ToolError::new("internal", format!("{}: {e}", docx_path.display())))?;
        docx_bytes_len = Some(docx_bytes.len());
        written_docx = Some(docx_path.display().to_string());
    }

    Ok(json!({
        "input_path": input_path.display().to_string(),
        "written": output_path.display().to_string(),
        "style": processed.style,
        "citations_resolved": processed.citations_resolved,
        "crossrefs_resolved": processed.crossrefs_resolved,
        "bib_entries_loaded": processed.bib_entries_loaded,
        "unresolved_citations": processed.unresolved_citations,
        "unresolved_crossrefs": processed.unresolved_crossrefs,
        "written_docx": written_docx,
        "docx_bytes": docx_bytes_len,
    }))
}

fn export_policy_shinkyu_docx(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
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
    let title = args.opt_str("title")?.unwrap_or("新旧対照表");
    let before_md = fs::read_to_string(&before_path)
        .map_err(|e| ToolError::invalid(format!("{}: {e}", before_path.display())))?;
    let after_md = fs::read_to_string(&after_path)
        .map_err(|e| ToolError::invalid(format!("{}: {e}", after_path.display())))?;

    let (docx_bytes, summary) = export_markdown_shinkyu_docx(&before_md, &after_md, title)
        .map_err(|e| ToolError::invalid(format!("Shinkyu DOCX export failed: {e}")))?;
    fs::write(&output_path, &docx_bytes)
        .map_err(|e| ToolError::new("internal", format!("{}: {e}", output_path.display())))?;

    Ok(json!({
        "before_path": before_path.display().to_string(),
        "after_path": after_path.display().to_string(),
        "written": output_path.display().to_string(),
        "bytes": docx_bytes.len(),
        "changed_sections": summary.changed_sections,
        "unchanged_sections": summary.unchanged_sections,
    }))
}

fn get_policy_lint(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let (md, source) = if let Some(p) = args.opt_str("path")? {
        let real = paths::resolve(&service.allow_dirs, p, MD_EXTS, true)?;
        let text = fs::read_to_string(&real)
            .map_err(|e| ToolError::invalid(format!("{}: {e}", real.display())))?;
        (text, real.display().to_string())
    } else if let Some(raw) = args.opt_str("markdown")? {
        (raw.to_owned(), "<inline>".to_owned())
    } else {
        return Err(ToolError::invalid(
            "either 'path' or 'markdown' must be provided",
        ));
    };

    let report = lint_policy_clauses(&md);
    Ok(json!({
        "source": source,
        "report": report,
    }))
}

fn export_reproducible_report(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let input_path =
        paths::resolve(&service.allow_dirs, args.str_arg("input_path")?, MD_EXTS, true)?;
    let output_path = paths::resolve(
        &service.allow_dirs,
        args.str_arg("output_path")?,
        MD_EXTS,
        false,
    )?;
    let md = fs::read_to_string(&input_path)
        .map_err(|e| ToolError::invalid(format!("{}: {e}", input_path.display())))?;
    let preloaded = BTreeMap::new();
    let rendered = render_reproducible_markdown(&md, input_path.parent(), &preloaded);

    fs::write(&output_path, rendered.markdown.as_bytes())
        .map_err(|e| ToolError::new("internal", format!("{}: {e}", output_path.display())))?;

    let mut written_docx: Option<String> = None;
    let mut docx_bytes_len: Option<usize> = None;
    if let Some(docx_raw) = args.opt_str("output_docx_path")? {
        let docx_path = paths::resolve(&service.allow_dirs, docx_raw, &["docx"], false)?;
        let opened = ibis_formats::markdown::open_markdown(rendered.markdown.as_bytes().to_vec())
            .map_err(|e| ToolError::invalid(format!("DOCX render failed: {e}")))?;
        let docx_bytes = opened
            .source
            .save(&opened.presentation, ibis_formats::SaveOptions::default())
            .map_err(|e| ToolError::invalid(format!("DOCX save failed: {e}")))?;
        fs::write(&docx_path, &docx_bytes)
            .map_err(|e| ToolError::new("internal", format!("{}: {e}", docx_path.display())))?;
        docx_bytes_len = Some(docx_bytes.len());
        written_docx = Some(docx_path.display().to_string());
    }

    Ok(json!({
        "input_path": input_path.display().to_string(),
        "written": output_path.display().to_string(),
        "queries_executed": rendered.queries_executed,
        "tables_rendered": rendered.tables_rendered,
        "charts_rendered": rendered.charts_rendered,
        "warnings": rendered.warnings,
        "written_docx": written_docx,
        "docx_bytes": docx_bytes_len,
    }))
}

fn export_changelog_report(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let input_path =
        paths::resolve(&service.allow_dirs, args.str_arg("input_path")?, MD_EXTS, true)?;
    let output_docx = paths::resolve(
        &service.allow_dirs,
        args.str_arg("output_docx_path")?,
        &["docx"],
        false,
    )?;
    let title = args.opt_str("title")?.unwrap_or("Release Notes");
    let md = fs::read_to_string(&input_path)
        .map_err(|e| ToolError::invalid(format!("{}: {e}", input_path.display())))?;

    let (docx_bytes, summary) = export_changelog_docx(&md, title)
        .map_err(|e| ToolError::invalid(format!("Changelog DOCX export failed: {e}")))?;
    fs::write(&output_docx, &docx_bytes)
        .map_err(|e| ToolError::new("internal", format!("{}: {e}", output_docx.display())))?;

    Ok(json!({
        "input_path": input_path.display().to_string(),
        "written_docx": output_docx.display().to_string(),
        "docx_bytes": docx_bytes.len(),
        "versions": summary.versions,
        "entry_count": summary.entries.len(),
    }))
}

fn export_manual_profile(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let input_path =
        paths::resolve(&service.allow_dirs, args.str_arg("input_path")?, MD_EXTS, true)?;
    let output_path = paths::resolve(
        &service.allow_dirs,
        args.str_arg("output_path")?,
        MD_EXTS,
        false,
    )?;
    let profile = args.opt_str("profile")?;
    let md = fs::read_to_string(&input_path)
        .map_err(|e| ToolError::invalid(format!("{}: {e}", input_path.display())))?;
    let res = normalize_markdown_dialects(&md, profile);
    fs::write(&output_path, res.markdown.as_bytes())
        .map_err(|e| ToolError::new("internal", format!("{}: {e}", output_path.display())))?;

    let mut written_docx: Option<String> = None;
    let mut docx_bytes_len: Option<usize> = None;
    if let Some(docx_raw) = args.opt_str("output_docx_path")? {
        let docx_path = paths::resolve(&service.allow_dirs, docx_raw, &["docx"], false)?;
        let opened = ibis_formats::markdown::open_markdown(res.markdown.as_bytes().to_vec())
            .map_err(|e| ToolError::invalid(format!("DOCX render failed: {e}")))?;
        let docx_bytes = opened
            .source
            .save(&opened.presentation, ibis_formats::SaveOptions::default())
            .map_err(|e| ToolError::invalid(format!("DOCX save failed: {e}")))?;
        fs::write(&docx_path, &docx_bytes)
            .map_err(|e| ToolError::new("internal", format!("{}: {e}", docx_path.display())))?;
        docx_bytes_len = Some(docx_bytes.len());
        written_docx = Some(docx_path.display().to_string());
    }

    Ok(json!({
        "input_path": input_path.display().to_string(),
        "written": output_path.display().to_string(),
        "profile": res.profile,
        "containers_converted": res.containers_converted,
        "keycaps_converted": res.keycaps_converted,
        "training_blocks_processed": res.training_blocks_processed,
        "written_docx": written_docx,
        "docx_bytes": docx_bytes_len,
    }))
}

fn export_vault_tasks_tool(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let vault_raw = args.str_arg("vault_dir")?;
    let vault_dir = paths::resolve_output_dir(&service.allow_dirs, vault_raw)?;
    if !vault_dir.is_dir() {
        return Err(ToolError::new("file_not_found", vault_raw.to_owned()));
    }
    let output_xlsx = paths::resolve(
        &service.allow_dirs,
        args.str_arg("output_xlsx_path")?,
        &["xlsx"],
        false,
    )?;
    let today = args.opt_str("today")?.unwrap_or("2026-12-08");

    let mut md_paths = Vec::new();
    collect_faq_files_recursive(&vault_dir, &mut md_paths)?;
    md_paths.sort();

    let mut files = BTreeMap::new();
    for path in md_paths {
        let rel = path
            .strip_prefix(&vault_dir)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        let text = fs::read_to_string(&path)
            .map_err(|e| ToolError::invalid(format!("{}: {e}", path.display())))?;
        files.insert(rel, text);
    }

    let report = collect_vault_tasks(&files, today);
    let xlsx_bytes = export_vault_tasks_xlsx(&report)
        .map_err(|e| ToolError::invalid(format!("Vault tasks XLSX export failed: {e}")))?;
    fs::write(&output_xlsx, &xlsx_bytes)
        .map_err(|e| ToolError::new("internal", format!("{}: {e}", output_xlsx.display())))?;

    Ok(json!({
        "vault_dir": vault_dir.display().to_string(),
        "written_xlsx": output_xlsx.display().to_string(),
        "bytes": xlsx_bytes.len(),
        "report": report,
    }))
}

fn export_ai_markdown_tool(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let (markdown, base_dir): (String, Option<PathBuf>) = if let Some(p) = args.opt_str("path")? {
        let real = paths::resolve(&service.allow_dirs, p, MD_EXTS, true)?;
        let text = fs::read_to_string(&real)
            .map_err(|e| ToolError::invalid(format!("{}: {e}", real.display())))?;
        (text, real.parent().map(Path::to_path_buf))
    } else if let Some(raw) = args.opt_str("markdown")? {
        (raw.to_owned(), None)
    } else {
        return Err(ToolError::invalid(
            "either 'path' or 'markdown' must be provided",
        ));
    };

    let targets = parse_targets_arg(args)?;
    let target_refs: Vec<&str> = targets.iter().map(String::as_str).collect();
    let audience = parse_audience_arg(args)?;
    let include_front_matter = args.opt_bool("include_front_matter")?.unwrap_or(false);
    let expand_structured_fences = args.opt_bool("expand_structured_fences")?.unwrap_or(true);
    let strip_layout_containers = args.opt_bool("strip_layout_containers")?.unwrap_or(true);

    let doc = export_ai_markdown_document(
        &markdown,
        &AiMarkdownExportOptions {
            base_dir: base_dir.as_deref(),
            targets: &target_refs,
            audience,
            ai: AiMarkdownOptions {
                include_front_matter,
                expand_structured_fences,
                strip_layout_containers,
                normalize_blank_lines: true,
            },
            ..Default::default()
        },
    )
    .map_err(|e| ToolError::invalid(format!("AI Markdown export failed: {e}")))?;

    let mut result = json!({
        "title": doc.title,
        "description": doc.description,
        "estimated_tokens": doc.estimated_tokens,
        "bytes": doc.markdown.len(),
    });
    if let Some(out_raw) = args.opt_str("output_path")? {
        let out_path = paths::resolve(&service.allow_dirs, out_raw, MD_EXTS, false)?;
        fs::write(&out_path, doc.markdown.as_bytes())
            .map_err(|e| ToolError::new("internal", format!("{}: {e}", out_path.display())))?;
        result["written"] = json!(out_path.display().to_string());
    } else {
        result["markdown"] = json!(doc.markdown);
    }
    Ok(result)
}

fn export_llms_txt_tool(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let dir_raw = args.str_arg("input_dir")?;
    let input_dir = paths::resolve_output_dir(&service.allow_dirs, dir_raw)?;
    if !input_dir.is_dir() {
        return Err(ToolError::new("file_not_found", dir_raw.to_owned()));
    }

    let targets = parse_targets_arg(args)?;
    let target_refs: Vec<&str> = targets.iter().map(String::as_str).collect();
    let audience = parse_audience_arg(args)?;

    let mut llms_opts = LlmsOptions::default();
    if let Some(title) = args.opt_str("title")? {
        llms_opts.title = title.to_owned();
    }
    if let Some(summary) = args.opt_str("summary")? {
        llms_opts.summary = Some(summary.to_owned());
    }
    if let Some(base_url) = args.opt_str("base_url")? {
        llms_opts.base_url = Some(base_url.to_owned());
    }
    if let Some(sec) = args.opt_str("default_section")? {
        llms_opts.default_section = sec.to_owned();
    }

    let out = export_directory_llms_txt(&input_dir, &llms_opts, &target_refs, audience)
        .map_err(|e| ToolError::invalid(format!("llms.txt export failed: {e}")))?;

    let llms_path_str = match args.opt_str("output_path")? {
        Some(p) => p.to_owned(),
        None => input_dir.join("llms.txt").display().to_string(),
    };
    let llms_path = paths::resolve(&service.allow_dirs, &llms_path_str, &["txt", "md"], false)?;
    fs::write(&llms_path, out.llms_txt.as_bytes())
        .map_err(|e| ToolError::new("internal", format!("{}: {e}", llms_path.display())))?;

    let mut res = json!({
        "input_dir": input_dir.display().to_string(),
        "written": llms_path.display().to_string(),
        "bytes": out.llms_txt.len(),
        "entry_count": out.entries.len(),
        "total_estimated_tokens": out.total_estimated_tokens,
        "entries": out.entries,
    });

    if let Some(full_raw) = args.opt_str("full_output_path")? {
        let full_path = paths::resolve(&service.allow_dirs, full_raw, &["txt", "md"], false)?;
        fs::write(&full_path, out.llms_full_txt.as_bytes())
            .map_err(|e| ToolError::new("internal", format!("{}: {e}", full_path.display())))?;
        res["full_written"] = json!(full_path.display().to_string());
        res["full_bytes"] = json!(out.llms_full_txt.len());
    }

    Ok(res)
}

fn export_typst_tool(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let (markdown, base_dir) = if let Some(path_raw) = args.opt_str("path")? {
        let real = paths::resolve(&service.allow_dirs, path_raw, MD_EXTS, true)?;
        let text = fs::read_to_string(&real)
            .map_err(|e| ToolError::new("internal", format!("{}: {e}", real.display())))?;
        (text, real.parent().map(std::path::Path::to_path_buf))
    } else if let Some(raw) = args.opt_str("markdown")? {
        (raw.to_owned(), None)
    } else {
        return Err(ToolError::invalid("either 'path' or 'markdown' must be provided"));
    };

    let typst = export_markdown_typst(&markdown, base_dir.as_deref(), &TypstExportOptions::default())
        .map_err(|e| ToolError::invalid(format!("typst export failed: {e}")))?;

    if let Some(out_raw) = args.opt_str("output_path")? {
        let out_path = paths::resolve(&service.allow_dirs, out_raw, &["typ"], false)?;
        fs::write(&out_path, typst.as_bytes())
            .map_err(|e| ToolError::new("internal", format!("{}: {e}", out_path.display())))?;
        Ok(json!({ "written": out_path.display().to_string(), "bytes": typst.len() }))
    } else {
        Ok(json!({ "typst": typst, "bytes": typst.len() }))
    }
}

fn export_webpub_manifest_tool(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let (markdown, stem) = if let Some(path_raw) = args.opt_str("path")? {
        let real = paths::resolve(&service.allow_dirs, path_raw, MD_EXTS, true)?;
        let text = fs::read_to_string(&real)
            .map_err(|e| ToolError::new("internal", format!("{}: {e}", real.display())))?;
        let s = real.file_stem().and_then(|n| n.to_str()).unwrap_or("document").to_owned();
        (text, s)
    } else if let Some(raw) = args.opt_str("markdown")? {
        (raw.to_owned(), "document".to_owned())
    } else {
        return Err(ToolError::invalid("either 'path' or 'markdown' must be provided"));
    };

    let entries = vec![PublicationEntry {
        url: format!("{stem}.html"),
        title: stem,
        rel: None,
    }];
    let manifest = export_markdown_webpub_manifest(&markdown, &entries, &[])
        .map_err(|e| ToolError::invalid(format!("webpub manifest export failed: {e}")))?;
    if let Some(out_raw) = args.opt_str("output_path")? {
        let out_path = paths::resolve(&service.allow_dirs, out_raw, &["json"], false)?;
        let json_str = serde_json::to_string_pretty(&manifest)
            .map_err(|e| ToolError::new("internal", e.to_string()))?;
        fs::write(&out_path, json_str.as_bytes())
            .map_err(|e| ToolError::new("internal", format!("{}: {e}", out_path.display())))?;
        Ok(json!({ "written": out_path.display().to_string(), "bytes": json_str.len() }))
    } else {
        Ok(json!({ "manifest": manifest }))
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn load_typeset_fonts_arg(
    service: &Service,
    args: &Value,
) -> Result<ibis_formats::typeset::FontBundle, ToolError> {
    if let Some(raw_arr) = args.get("font_paths").and_then(Value::as_array)
        && !raw_arr.is_empty()
    {
        let mut bundle = ibis_formats::typeset::FontBundle::new();
        let font_exts = ["ttf", "otf", "ttc", "otc", "woff", "woff2"];
        for (idx, item) in raw_arr.iter().enumerate() {
            let p = item
                .as_str()
                .ok_or_else(|| ToolError::invalid("font_paths entries must be strings"))?;
            let real = paths::resolve(&service.allow_dirs, p, &font_exts, true)?;
            let role = if idx == 0 {
                ibis_formats::typeset::FontRole::Regular
            } else {
                ibis_formats::typeset::FontRole::CjkFallback
            };
            ibis_formats::typeset::load_font_file(&mut bundle, role, &real, None, None)
                .map_err(|e| ToolError::invalid(format!("font load failed: {e}")))?;
        }
        return Ok(bundle);
    }
    let bundle = ibis_formats::typeset::load_auto_fonts();
    if bundle.is_empty() {
        return Err(ToolError::invalid(
            "no system fonts discovered; provide explicit 'font_paths'",
        ));
    }
    Ok(bundle)
}

#[cfg(not(target_arch = "wasm32"))]
fn export_typeset_pdf_tool(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let source_kind = args
        .opt_str("source_kind")?
        .unwrap_or("markdown")
        .to_ascii_lowercase();
    let out_raw = args.str_arg("output_path")?;
    let out_path = paths::resolve(&service.allow_dirs, out_raw, &["pdf"], false)?;
    let standard = match args.opt_str("standard")? {
        Some(s) => ibis_formats::typeset::parse_pdf_standard(s)
            .map_err(|e| ToolError::invalid(e.to_string()))?,
        None => ibis_formats::typeset::PdfStandard::Default,
    };
    let prefer_xslt = args
        .get("prefer_xslt")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let allow_safe_html = args
        .get("allow_safe_html")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let fonts = load_typeset_fonts_arg(service, args)?;

    let out = match source_kind.as_str() {
        "markdown" | "md" => {
            let (markdown, base_dir) = if let Some(path_raw) = args.opt_str("path")? {
                let real = paths::resolve(&service.allow_dirs, path_raw, MD_EXTS, true)?;
                let text = fs::read_to_string(&real)
                    .map_err(|e| ToolError::new("internal", format!("{}: {e}", real.display())))?;
                (text, real.parent().map(std::path::Path::to_path_buf))
            } else if let Some(raw) = args.opt_str("markdown")? {
                (raw.to_owned(), None)
            } else {
                return Err(ToolError::invalid("either 'path' or 'markdown' must be provided"));
            };
            let opts = ibis_formats::typeset::TypesetPdfOptions {
                title: args.opt_str("title")?,
                lang: args.opt_str("lang")?,
                standard,
                writing_mode: args.opt_str("writing_mode")?,
                page_size: args.opt_str("page_size")?,
                allow_safe_html,
                base_dir: base_dir.as_deref(),
                ..ibis_formats::typeset::TypesetPdfOptions::default()
            };
            ibis_formats::typeset::render_markdown_to_typeset_pdf(&markdown, &fonts, &opts)
                .map_err(|e| ToolError::invalid(format!("typeset PDF export failed: {e}")))?
        }
        "html" => {
            let html = if let Some(path_raw) = args.opt_str("path")? {
                let real = paths::resolve(&service.allow_dirs, path_raw, &["html", "htm"], true)?;
                fs::read_to_string(&real)
                    .map_err(|e| ToolError::new("internal", format!("{}: {e}", real.display())))?
            } else if let Some(raw) = args.opt_str("html")? {
                raw.to_owned()
            } else {
                return Err(ToolError::invalid("either 'path' or 'html' must be provided"));
            };
            let opts = ibis_formats::typeset::TypesetPdfOptions {
                title: args.opt_str("title")?,
                lang: args.opt_str("lang")?,
                standard,
                writing_mode: args.opt_str("writing_mode")?,
                page_size: args.opt_str("page_size")?,
                allow_safe_html,
                ..ibis_formats::typeset::TypesetPdfOptions::default()
            };
            ibis_formats::typeset::render_html_to_typeset_pdf(&html, &fonts, &opts)
                .map_err(|e| ToolError::invalid(format!("typeset PDF export failed: {e}")))?
        }
        "egov" | "xml" => {
            let path_raw = args.str_arg("path")?;
            let real = paths::resolve(&service.allow_dirs, path_raw, &["xml", "xtx", "zip"], true)?;
            let data = fs::read(&real)
                .map_err(|e| ToolError::new("internal", format!("{}: {e}", real.display())))?;
            let opts = ibis_formats::typeset::TypesetPdfOptions {
                title: args.opt_str("title")?,
                lang: args.opt_str("lang")?,
                standard,
                writing_mode: args.opt_str("writing_mode")?,
                page_size: args.opt_str("page_size")?,
                allow_safe_html,
                ..ibis_formats::typeset::TypesetPdfOptions::default()
            };
            ibis_formats::typeset::render_egov_to_typeset_pdf(&data, prefer_xslt, &fonts, &opts)
                .map_err(|e| ToolError::invalid(format!("typeset PDF export failed: {e}")))?
        }
        "webpub" => {
            let dir_raw = args.str_arg("path")?;
            let dir = paths::resolve_output_dir(&service.allow_dirs, dir_raw)?;
            if !dir.is_dir() {
                return Err(ToolError::new("file_not_found", dir_raw.to_owned()));
            }
            let opts = ibis_formats::typeset::TypesetPdfOptions {
                title: args.opt_str("title")?,
                lang: args.opt_str("lang")?,
                standard,
                writing_mode: args.opt_str("writing_mode")?,
                page_size: args.opt_str("page_size")?,
                allow_safe_html,
                ..ibis_formats::typeset::TypesetPdfOptions::default()
            };
            ibis_formats::typeset::render_webpub_dir_to_typeset_pdf(&dir, &fonts, &opts)
                .map_err(|e| ToolError::invalid(format!("typeset PDF export failed: {e}")))?
        }
        other => {
            return Err(ToolError::invalid(format!(
                "unsupported source_kind '{other}' (expected markdown, html, egov, or webpub)"
            )));
        }
    };

    fs::write(&out_path, &out.pdf_bytes)
        .map_err(|e| ToolError::new("internal", format!("{}: {e}", out_path.display())))?;
    Ok(json!({
        "output_path": out_path.display().to_string(),
        "bytes": out.pdf_bytes.len(),
        "page_count": out.page_count,
        "converged": out.converged,
        "outline_count": out.outline_count,
        "diagnostics": out.diagnostics,
    }))
}

#[cfg(not(target_arch = "wasm32"))]
fn get_typeset_diagnostics_tool(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let source_kind = args
        .opt_str("source_kind")?
        .unwrap_or("markdown")
        .to_ascii_lowercase();
    let allow_safe_html = args
        .get("allow_safe_html")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let fonts = load_typeset_fonts_arg(service, args)?;

    let report = match source_kind.as_str() {
        "markdown" | "md" => {
            let (markdown, base_dir) = if let Some(path_raw) = args.opt_str("path")? {
                let real = paths::resolve(&service.allow_dirs, path_raw, MD_EXTS, true)?;
                let text = fs::read_to_string(&real)
                    .map_err(|e| ToolError::new("internal", format!("{}: {e}", real.display())))?;
                (text, real.parent().map(std::path::Path::to_path_buf))
            } else if let Some(raw) = args.opt_str("markdown")? {
                (raw.to_owned(), None)
            } else {
                return Err(ToolError::invalid("either 'path' or 'markdown' must be provided"));
            };
            let opts = ibis_formats::typeset::TypesetPdfOptions {
                writing_mode: args.opt_str("writing_mode")?,
                page_size: args.opt_str("page_size")?,
                allow_safe_html,
                base_dir: base_dir.as_deref(),
                ..ibis_formats::typeset::TypesetPdfOptions::default()
            };
            ibis_formats::typeset::check_markdown_typeset_layout(&markdown, &fonts, &opts)
                .map_err(|e| ToolError::invalid(format!("typeset diagnostics failed: {e}")))?
        }
        "html" => {
            let html = if let Some(path_raw) = args.opt_str("path")? {
                let real = paths::resolve(&service.allow_dirs, path_raw, &["html", "htm"], true)?;
                fs::read_to_string(&real)
                    .map_err(|e| ToolError::new("internal", format!("{}: {e}", real.display())))?
            } else if let Some(raw) = args.opt_str("html")? {
                raw.to_owned()
            } else {
                return Err(ToolError::invalid("either 'path' or 'html' must be provided"));
            };
            let opts = ibis_formats::typeset::TypesetPdfOptions {
                writing_mode: args.opt_str("writing_mode")?,
                page_size: args.opt_str("page_size")?,
                allow_safe_html,
                ..ibis_formats::typeset::TypesetPdfOptions::default()
            };
            ibis_formats::typeset::check_html_typeset_layout(&html, &fonts, &opts)
                .map_err(|e| ToolError::invalid(format!("typeset diagnostics failed: {e}")))?
        }
        other => {
            return Err(ToolError::invalid(format!(
                "unsupported source_kind '{other}' (expected markdown or html)"
            )));
        }
    };
    serde_json::to_value(report).map_err(|e| ToolError::new("internal", e.to_string()))
}

#[cfg(not(target_arch = "wasm32"))]
fn export_typeset_epub_tool(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let source_kind = args
        .opt_str("source_kind")?
        .unwrap_or("markdown")
        .to_ascii_lowercase();
    let out_raw = args.str_arg("output_path")?;
    let out_path = paths::resolve(&service.allow_dirs, out_raw, &["epub"], false)?;
    let allow_safe_html = args
        .get("allow_safe_html")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let authors: Vec<String> = match args.get("authors").filter(|v| !v.is_null()) {
        Some(v) => v
            .as_array()
            .ok_or_else(|| ToolError::invalid("authors must be an array of strings"))?
            .iter()
            .map(|item| {
                item.as_str()
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        ToolError::invalid("each element of authors must be a non-empty string")
                    })
            })
            .collect::<Result<Vec<_>, _>>()?,
        None => Vec::new(),
    };
    let author_refs: Vec<&str> = authors.iter().map(String::as_str).collect();

    let out = match source_kind.as_str() {
        "markdown" | "md" => {
            let (markdown, base_dir) = if let Some(path_raw) = args.opt_str("path")? {
                let real = paths::resolve(&service.allow_dirs, path_raw, MD_EXTS, true)?;
                let text = fs::read_to_string(&real)
                    .map_err(|e| ToolError::new("internal", format!("{}: {e}", real.display())))?;
                (text, real.parent().map(std::path::Path::to_path_buf))
            } else if let Some(raw) = args.opt_str("markdown")? {
                (raw.to_owned(), None)
            } else {
                return Err(ToolError::invalid("either 'path' or 'markdown' must be provided"));
            };
            let opts = ibis_formats::typeset::TypesetEpubOptions {
                title: args.opt_str("title")?,
                lang: args.opt_str("lang")?,
                authors: &author_refs,
                publisher: args.opt_str("publisher")?,
                rights: args.opt_str("rights")?,
                writing_mode: args.opt_str("writing_mode")?,
                allow_safe_html,
                base_dir: base_dir.as_deref(),
                ..ibis_formats::typeset::TypesetEpubOptions::default()
            };
            ibis_formats::typeset::render_markdown_to_typeset_epub(&markdown, &opts)
                .map_err(|e| ToolError::invalid(format!("typeset EPUB export failed: {e}")))?
        }
        "html" => {
            let html = if let Some(path_raw) = args.opt_str("path")? {
                let real = paths::resolve(&service.allow_dirs, path_raw, &["html", "htm"], true)?;
                fs::read_to_string(&real)
                    .map_err(|e| ToolError::new("internal", format!("{}: {e}", real.display())))?
            } else if let Some(raw) = args.opt_str("html")? {
                raw.to_owned()
            } else {
                return Err(ToolError::invalid("either 'path' or 'html' must be provided"));
            };
            let opts = ibis_formats::typeset::TypesetEpubOptions {
                title: args.opt_str("title")?,
                lang: args.opt_str("lang")?,
                authors: &author_refs,
                publisher: args.opt_str("publisher")?,
                rights: args.opt_str("rights")?,
                writing_mode: args.opt_str("writing_mode")?,
                allow_safe_html,
                ..ibis_formats::typeset::TypesetEpubOptions::default()
            };
            ibis_formats::typeset::render_html_to_typeset_epub(&html, &opts)
                .map_err(|e| ToolError::invalid(format!("typeset EPUB export failed: {e}")))?
        }
        "webpub" => {
            let dir_raw = args.str_arg("path")?;
            let dir = paths::resolve_output_dir(&service.allow_dirs, dir_raw)?;
            if !dir.is_dir() {
                return Err(ToolError::new("file_not_found", dir_raw.to_owned()));
            }
            let opts = ibis_formats::typeset::TypesetEpubOptions {
                title: args.opt_str("title")?,
                lang: args.opt_str("lang")?,
                authors: &author_refs,
                publisher: args.opt_str("publisher")?,
                rights: args.opt_str("rights")?,
                writing_mode: args.opt_str("writing_mode")?,
                allow_safe_html,
                ..ibis_formats::typeset::TypesetEpubOptions::default()
            };
            ibis_formats::typeset::render_webpub_dir_to_typeset_epub(&dir, &opts)
                .map_err(|e| ToolError::invalid(format!("typeset EPUB export failed: {e}")))?
        }
        other => {
            return Err(ToolError::invalid(format!(
                "unsupported source_kind '{other}' (expected markdown, html, or webpub)"
            )));
        }
    };

    fs::write(&out_path, &out.epub_bytes)
        .map_err(|e| ToolError::new("internal", format!("{}: {e}", out_path.display())))?;
    Ok(json!({
        "output_path": out_path.display().to_string(),
        "bytes": out.epub_bytes.len(),
    }))
}

#[cfg(target_arch = "wasm32")]
fn export_typeset_epub_tool(_service: &mut Service, _args: &Value) -> Result<Value, ToolError> {
    Err(ToolError::invalid(
        "sorane-typeset tools require a native target with typeset feature enabled",
    ))
}

#[cfg(target_arch = "wasm32")]
fn export_typeset_pdf_tool(_service: &mut Service, _args: &Value) -> Result<Value, ToolError> {
    Err(ToolError::invalid(
        "sorane-typeset tools require a native target with filesystem font access",
    ))
}

#[cfg(target_arch = "wasm32")]
fn get_typeset_diagnostics_tool(_service: &mut Service, _args: &Value) -> Result<Value, ToolError> {
    Err(ToolError::invalid(
        "sorane-typeset tools require a native target with filesystem font access",
    ))
}

pub(crate) fn tools() -> Vec<Tool> {
    vec![
        Tool {
            name: "app_get_spec_diagnostics",
            description: "Run static diagnostics on a software specification, international standard, GOV-accessible, Agent Skill, or MADR Markdown document (REQ-* traceability, ui-spec <-> browser html ID cross-check, state-table reachability, ISO/IEC/IETF RFC 2119/ITU-T normative linter, sorane-mark domain lint profiles with auto-fix and SARIF 2.1.0 output).",
            access: Access::Read,
            returns_content: true,
            schema: &|| {
                object(
                    &[
                        ("path", string("Readable .md / .markdown file path (mutually exclusive with markdown).")),
                        ("markdown", string("Inline Markdown text to diagnose when path is omitted.")),
                        ("mode", json!({"enum": ["all", "spec", "standards", "sorane-mark"], "description": "Which linter suite to run (default: all; use sorane-mark or set lint_profile/fix/sarif to run sorane-mark linting)."})),
                        ("lint_profile", json!({"enum": ["gov-accessible", "agent-skill", "madr", "standards"], "description": "Preset domain lint profile for sorane-mark (auto-detected from frontmatter lint_profile or SKILL.md when omitted)."})),
                        ("fix", boolean("Apply safe non-destructive sorane-mark auto-fixes and return fixed_markdown + applied_fixes (default: false).")),
                        ("sarif", boolean("Include a SARIF 2.1.0 JSON log in the 'sarif' field (default: false).")),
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
        Tool {
            name: "app_export_ietf_rfc_markdown",
            description: "Import a classic IETF RFC (.txt) or xml2rfc v3 (.xml) document into soraneDocs Rich Markdown with auto-upgraded ascii-art SVG diagrams, [[RFCxxxx]] links, and structured references blocks (optionally also rendering directly to .docx).",
            access: Access::File,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        ("input_path", string("Readable IETF RFC .txt or xml2rfc v3 .xml file path.")),
                        ("output_path", string("Destination .md / .markdown file path.")),
                        ("output_docx_path", string("Optional destination .docx path to immediately render the imported RFC with SVG diagrams.")),
                    ],
                    &["input_path", "output_path"],
                )
            },
            run: export_ietf_rfc_markdown,
        },
        Tool {
            name: "app_get_vault_impact",
            description: "Run Vault-wide cross-file impact analysis across Markdown specifications, international standards, and FAQ files (tracks REQ-*, ADR-*, SCR-*, FAQ-*, RFC*, ISO*/IEC*, ITU* definitions, references, unresolved citations, orphan definitions, and focus_id blast radius).",
            access: Access::Read,
            returns_content: true,
            schema: &|| {
                object(
                    &[
                        ("vault_dir", string("Readable Markdown Vault directory to scan recursively.")),
                        ("focus_id", string("Optional identifier (e.g. 'REQ-001', 'ADR-012', 'FAQ-TAX-001', 'RFC9052') to compute direct and co-occurring change impact.")),
                    ],
                    &["vault_dir"],
                )
            },
            run: get_vault_impact,
        },
        Tool {
            name: "app_export_academic_markdown",
            description: "Resolve Pandoc citations ([@key1; @key2, p. 42]) against BibTeX (.bib or inline ```bibtex) in IEEE, APA, or Japan SIST 02 style, auto-number Quarto/pandoc-crossref anchors ({#fig:id}, {#tbl:id}, {#eq:id}, {#sec:id}), and optionally export directly to .docx.",
            access: Access::File,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        ("input_path", string("Readable .md / .markdown manuscript path.")),
                        ("output_path", string("Destination .md / .markdown path with resolved citations and cross-references.")),
                        ("bibtex_path", string("Optional external BibTeX (.bib) file path.")),
                        ("citation_style", json!({"enum": ["ieee", "apa", "sist02"], "description": "Citation format (default: frontmatter citation_style or ieee)."})),
                        ("output_docx_path", string("Optional destination .docx path to immediately render the academic manuscript.")),
                    ],
                    &["input_path", "output_path"],
                )
            },
            run: export_academic_markdown,
        },
        Tool {
            name: "app_export_policy_shinkyu_docx",
            description: "Generate a Japanese two-column side-by-side Shinkyu Taishouhyou (現行｜改定案) .docx comparing two revisions of a policy, regulation, or contract Markdown document.",
            access: Access::File,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        ("before_path", string("Readable path to the current/older policy .md document.")),
                        ("after_path", string("Readable path to the revised policy .md document.")),
                        ("output_path", string("Destination .docx path for the two-column Shinkyu table.")),
                        ("title", string("Optional document title (default: '新旧対照表').")),
                    ],
                    &["before_path", "after_path", "output_path"],
                )
            },
            run: export_policy_shinkyu_docx,
        },
        Tool {
            name: "app_get_policy_lint",
            description: "Lint a legal, corporate policy, or terms-of-service Markdown document for clause numbering gaps/duplicates (第N条 / Article N), dangling clause cross-references, and unresolved {{placeholder}} variables.",
            access: Access::Read,
            returns_content: true,
            schema: &|| {
                object(
                    &[
                        ("path", string("Readable .md / .markdown policy path (mutually exclusive with markdown).")),
                        ("markdown", string("Inline Markdown text to lint when path is omitted.")),
                    ],
                    &[],
                )
            },
            run: get_policy_lint,
        },
        Tool {
            name: "app_export_reproducible_report",
            description: "Evaluate ```sql source=\"...\" render=\"table|chart\" fences against CSV, TSV, or JSONL data files, expanding live query results into GFM tables and native Office ```chart blocks (and optionally rendering directly to .docx).",
            access: Access::File,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        ("input_path", string("Readable .md / .markdown report template path.")),
                        ("output_path", string("Destination .md / .markdown path with live data expanded.")),
                        ("output_docx_path", string("Optional destination .docx path with native tables and editable charts.")),
                    ],
                    &["input_path", "output_path"],
                )
            },
            run: export_reproducible_report,
        },
        Tool {
            name: "app_export_changelog_report",
            description: "Parse a Keep a Changelog (CHANGELOG.md) document and export customer-ready structured release notes as a native Word (.docx) file.",
            access: Access::File,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        ("input_path", string("Readable CHANGELOG.md path.")),
                        ("output_docx_path", string("Destination .docx path for formatted release notes.")),
                        ("title", string("Optional document title (default: 'Release Notes').")),
                    ],
                    &["input_path", "output_docx_path"],
                )
            },
            run: export_changelog_report,
        },
        Tool {
            name: "app_export_manual_profile",
            description: "Normalize Docusaurus/VitePress/Zenn alert containers and <kbd> keycaps, and filter single-source training manuals into 'instructor' (with answers/notes) or 'student' (masked answer boxes) editions in Markdown and optional .docx.",
            access: Access::File,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        ("input_path", string("Readable manual or training .md path.")),
                        ("output_path", string("Destination normalized .md path.")),
                        ("profile", json!({"enum": ["instructor", "student"], "description": "Output edition profile (default: instructor)."})),
                        ("output_docx_path", string("Optional destination .docx path.")),
                    ],
                    &["input_path", "output_path"],
                )
            },
            run: export_manual_profile,
        },
        Tool {
            name: "app_export_vault_tasks_xlsx",
            description: "Aggregate meeting-minutes and project action items (- [ ] / - [x] with @assignee, due dates, and #tags) across a Markdown Vault, detect overdue tasks, and export a structured Excel (.xlsx) tracker.",
            access: Access::File,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        ("vault_dir", string("Readable Markdown Vault directory to scan recursively.")),
                        ("output_xlsx_path", string("Destination .xlsx path for the action-item tracker.")),
                        ("today", string("Reference ISO date YYYY-MM-DD for overdue checks (default: '2026-12-08').")),
                    ],
                    &["vault_dir", "output_xlsx_path"],
                )
            },
            run: export_vault_tasks_tool,
        },
        Tool {
            name: "app_export_ai_markdown",
            description: "Export edition-selected, fence-expanded, layout-normalized AI-Ready Markdown with token estimation (via sorane-mark 1.0), either writing output_path or returning markdown directly.",
            access: Access::File,
            returns_content: true,
            schema: &|| {
                object(
                    &[
                        ("path", string("Readable .md / .markdown file path (mutually exclusive with markdown).")),
                        ("markdown", string("Inline Markdown text when path is omitted.")),
                        ("output_path", string("Optional destination .md / .markdown file path (when omitted, returns exported markdown in JSON).")),
                        ("targets", json!({"type": "array", "items": {"type": "string"}, "description": "Optional publication targets filter (default: ['rag', 'doc', 'list', 'summary'])."})),
                        ("audience", json!({"enum": ["internal", "external"], "description": "Optional audience filter overriding front matter."})),
                        ("include_front_matter", boolean("Preserve YAML/TOML front matter in exported Markdown (default: false).")),
                        ("expand_structured_fences", boolean("Expand policy/arch/roadmap/spec fences into readable plain text (default: true).")),
                        ("strip_layout_containers", boolean("Convert tabs/columns/cards/MyST layout directives to portable Markdown (default: true).")),
                    ],
                    &[],
                )
            },
            run: export_ai_markdown_tool,
        },
        Tool {
            name: "app_export_llms_txt",
            description: "Generate llmstxt.org-compliant llms.txt index (and optional llms-full.txt concatenated corpus) with per-page summaries and token counts across a Markdown folder.",
            access: Access::File,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        ("input_dir", string("Readable folder containing Markdown documents to scan recursively.")),
                        ("output_path", string("Destination path for llms.txt (default: '<input_dir>/llms.txt').")),
                        ("full_output_path", string("Optional destination path for llms-full.txt concatenated AI-Ready Markdown corpus.")),
                        ("title", string("Top-level H1 title for llms.txt (default: 'Documentation').")),
                        ("summary", string("Optional blockquote summary under the H1 title.")),
                        ("base_url", string("Optional URL prefix prepended to relative entry links.")),
                        ("default_section", string("Default H2 section name for root-level files (default: 'Docs').")),
                        ("targets", json!({"type": "array", "items": {"type": "string"}, "description": "Optional publication targets filter."})),
                        ("audience", json!({"enum": ["internal", "external"], "description": "Optional audience filter."})),
                    ],
                    &["input_dir"],
                )
            },
            run: export_llms_txt_tool,
        },
        Tool {
            name: "app_export_typst",
            description: "Export a Markdown document to pure-Rust Typst (.typ) source via sorane-mark 1.0.",
            access: Access::File,
            returns_content: true,
            schema: &|| {
                object(
                    &[
                        ("path", string("Readable .md / .markdown file path (mutually exclusive with markdown).")),
                        ("markdown", string("Inline Markdown text when path is omitted.")),
                        ("output_path", string("Optional destination .typ file path.")),
                    ],
                    &[],
                )
            },
            run: export_typst_tool,
        },
        Tool {
            name: "app_export_webpub_manifest",
            description: "Generate a W3C / Vivliostyle Web Publication Manifest (publication.json) populated from Markdown front matter metadata via sorane-mark 1.0.",
            access: Access::File,
            returns_content: true,
            schema: &|| {
                object(
                    &[
                        ("path", string("Readable .md / .markdown file path (mutually exclusive with markdown).")),
                        ("markdown", string("Inline Markdown text when path is omitted.")),
                        ("output_path", string("Optional destination .json file path.")),
                    ],
                    &[],
                )
            },
            run: export_webpub_manifest_tool,
        },
        Tool {
            name: "app_export_typeset_pdf",
            description: "Render Markdown, HTML, e-Gov XML/XSLT ZIP, or a WebPub directory directly to a deterministic PDF via sorane-typeset 1.0.",
            access: Access::File,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        ("source_kind", json!({"enum": ["markdown", "html", "egov", "webpub"], "description": "Input source type (default: markdown)."})),
                        ("path", string("Readable input file path (or WebPub directory for source_kind=webpub).")),
                        ("markdown", string("Inline Markdown text when path is omitted (source_kind=markdown).")),
                        ("html", string("Inline HTML text when path is omitted (source_kind=html).")),
                        ("output_path", string("Destination .pdf file path.")),
                        ("title", string("Optional PDF metadata title.")),
                        ("lang", string("Optional BCP 47 language tag (e.g. 'ja', 'en').")),
                        ("writing_mode", json!({"enum": ["horizontal", "horizontal-tb", "vertical", "vertical-rl", "vertical-lr"], "description": "Optional CSS writing-mode override."})),
                        ("page_size", string("Optional CSS @page size override (e.g. 'A4', 'A4 landscape', 'JIS-B5').")),
                        ("standard", json!({"enum": ["default", "pdf-a2b", "pdf-a4", "pdf-x4", "pdf-ua1", "pdf-a2b-ua1"], "description": "Optional PDF conformance standard."})),
                        ("prefer_xslt", boolean("Apply embedded XSL stylesheets for e-Gov ZIP packages (default: true).")),
                        ("allow_safe_html", boolean("Allow XSS-safe HTML tags in Markdown sources (default: true).")),
                        ("font_paths", json!({"type": "array", "items": {"type": "string"}, "description": "Optional explicit font paths (.ttf/.otf/.ttc/.otc/.woff/.woff2); defaults to OS auto-discovery plus Bunsen OTC."})),
                    ],
                    &["output_path"],
                )
            },
            run: export_typeset_pdf_tool,
        },
        Tool {
            name: "app_export_typeset_epub",
            description: "Export Markdown, HTML, or a WebPub directory directly to a pure-Rust EPUB 3.3 archive via sorane-typeset 1.3 (supports technical books and Japanese vertical writing; no fonts required).",
            access: Access::File,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        ("source_kind", json!({"enum": ["markdown", "html", "webpub"], "description": "Input source type (default: markdown)."})),
                        ("path", string("Readable input file path (or WebPub directory for source_kind=webpub).")),
                        ("markdown", string("Inline Markdown text when path is omitted (source_kind=markdown).")),
                        ("html", string("Inline HTML text when path is omitted (source_kind=html).")),
                        ("output_path", string("Destination .epub file path.")),
                        ("title", string("Optional EPUB dc:title metadata.")),
                        ("lang", string("Optional BCP 47 language tag (e.g. 'ja', 'en').")),
                        ("writing_mode", json!({"enum": ["auto", "horizontal", "horizontal-rtl", "vertical-rl", "vertical-lr"], "description": "Optional EPUB writing mode and page progression direction."})),
                        ("publisher", string("Optional EPUB dc:publisher metadata.")),
                        ("rights", string("Optional EPUB dc:rights metadata.")),
                        ("authors", json!({"type": "array", "items": {"type": "string"}, "description": "Optional list of EPUB dc:creator authors."})),
                        ("allow_safe_html", boolean("Allow XSS-safe HTML tags in Markdown sources (default: true).")),
                    ],
                    &["output_path"],
                )
            },
            run: export_typeset_epub_tool,
        },
        Tool {
            name: "app_get_typeset_diagnostics",
            description: "Paginate Markdown or HTML via sorane-typeset 1.0 and return layout diagnostics (missing glyphs, convergence, page count) without writing a PDF.",
            access: Access::Read,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        ("source_kind", json!({"enum": ["markdown", "html"], "description": "Input source type (default: markdown)."})),
                        ("path", string("Readable input file path.")),
                        ("markdown", string("Inline Markdown text when path is omitted (source_kind=markdown).")),
                        ("html", string("Inline HTML text when path is omitted (source_kind=html).")),
                        ("writing_mode", json!({"enum": ["horizontal", "horizontal-tb", "vertical", "vertical-rl", "vertical-lr"], "description": "Optional CSS writing-mode override."})),
                        ("page_size", string("Optional CSS @page size override.")),
                        ("allow_safe_html", boolean("Allow XSS-safe HTML tags in Markdown sources (default: true).")),
                        ("font_paths", json!({"type": "array", "items": {"type": "string"}, "description": "Optional explicit font paths."})),
                    ],
                    &[],
                )
            },
            run: get_typeset_diagnostics_tool,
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

    #[test]
    fn rfc_import_and_vault_impact_mcp_tools_end_to_end() {
        let dir = tempfile::tempdir().unwrap();
        let allow = vec![dir.path().canonicalize().unwrap()];
        let mut svc = Service::new(&allow, false, Limits::default());

        // 1. Classic IETF RFC .txt -> Rich Markdown + SVG-upgraded DOCX
        let rfc_txt = dir.path().join("rfc9999.txt");
        fs::write(
            &rfc_txt,
            concat!(
                "Network Working Group                                          A. Author\n",
                "Request for Comments: 9999                                   Sorane Labs\n",
                "Category: Standards Track                                  December 2026\n",
                "\n",
                "                      Sample Signed Packet Protocol\n",
                "\n",
                "Abstract\n",
                "\n",
                "   This document defines a signed packet format using [RFC9052].\n",
                "\n",
                "1.  Introduction\n",
                "\n",
                "   Senders MUST transmit the header below:\n",
                "\n",
                "    0                   1                   2                   3\n",
                "    0 1 2 3 4 5 6 7 8 9 0 1 2 3 4 5 6 7 8 9 0 1 2 3 4 5 6 7 8 9 0 1\n",
                "   +-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+\n",
                "   |Version| Flags |                    Length                     |\n",
                "   +-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+\n",
                "\n",
                "RFC 9999              Sample Signed Packet Protocol        December 2026\n",
                "\x0c",
                "   The flow is depicted below:\n",
                "\n",
                "   +--------+     Packet     +--------+\n",
                "   | Client | -------------> | Server |\n",
                "\n",
                "RFC 9999              Sample Signed Packet Protocol        December 2026\n",
                "\x0c",
                "   |        | <------------- |        |\n",
                "   +--------+      ACK       +--------+\n",
                "   Figure 1: Handshake Overview\n",
                "\n",
                "   o  Clients MUST verify tags per [RFC9052].\n",
                "\n",
                "Author                     Standards Track                      [Page 1]\n",
                "\n",
                "2.  Normative References\n",
                "\n",
                "   [RFC9052]  Schaad, J., \"CBOR Object Signing and Encryption (COSE)\",\n",
                "              STD 96, RFC 9052, August 2022.\n",
            ),
        )
        .unwrap();

        let out_md = dir.path().join("rfc9999.md");
        let out_docx = dir.path().join("rfc9999.docx");
        let res_txt = svc
            .call(
                "app_export_ietf_rfc_markdown",
                &json!({
                    "input_path": rfc_txt.display().to_string(),
                    "output_path": out_md.display().to_string(),
                    "output_docx_path": out_docx.display().to_string(),
                }),
            )
            .expect("RFC .txt import succeeds");
        assert_eq!(res_txt["source_format"], "rfc-txt");
        assert_eq!(res_txt["docname"], "rfc9999");
        assert_eq!(res_txt["diagrams_upgraded"], 2);
        assert_eq!(res_txt["references_imported"], 1);
        assert!(out_docx.exists());
        assert!(res_txt["docx_bytes"].as_u64().unwrap() > 4000);
        let imported_md = fs::read_to_string(&out_md).unwrap();
        assert!(imported_md.contains("[[RFC9052]]"));
        assert!(imported_md.contains("```ascii-art"));
        assert!(imported_md.contains("*Figure 1: Handshake Overview*"));
        assert!(imported_md.contains("- Clients MUST verify tags per [[RFC9052]]."));
        assert!(imported_md.contains("```references"));
        assert!(!imported_md.contains("[Page 1]"));

        // 2. xml2rfc v3 .xml -> Rich Markdown round-trip (including dl, table, aside, Appendix)
        let rfc_xml = dir.path().join("rfc9999.xml");
        fs::write(
            &rfc_xml,
            r#"<?xml version="1.0" encoding="utf-8"?>
<rfc version="3" docName="draft-sorane-packet-00">
  <front>
    <title>Sample Signed Packet Protocol</title>
    <author fullname="Alice Author"/>
    <date year="2026"/>
    <abstract><t>Uses <xref target="RFC9052"/>.</t></abstract>
  </front>
  <middle>
    <section>
      <name>Packet Flow</name>
      <t>Endpoints <bcp14>MUST</bcp14> verify tags per <xref target="RFC9052"/>.</t>
      <dl>
        <dt>Issuer</dt><dd>Entity signing the payload.</dd>
      </dl>
      <table>
        <name>Header Fields</name>
        <thead><tr><th>Field</th><th>Bits</th></tr></thead>
        <tbody><tr><td>Version</td><td>4</td></tr></tbody>
      </table>
      <aside><t>Note: Ed25519 is mandatory to implement.</t></aside>
      <figure>
        <name>Flow</name>
        <artwork type="ascii-art"><![CDATA[
+--------+  TLS  +--------+
| Sender | ----> | Verify |
+--------+       +--------+
]]></artwork>
      </figure>
    </section>
  </middle>
  <back>
    <references>
      <name>Normative References</name>
      <reference anchor="RFC9052" target="https://www.rfc-editor.org/rfc/rfc9052">
        <front><title>CBOR Object Signing and Encryption (COSE)</title></front>
      </reference>
    </references>
    <section>
      <name>Appendix A. Examples</name>
      <t>Example hex payload.</t>
    </section>
  </back>
</rfc>"#,
        )
        .unwrap();
        let out_xml_md = dir.path().join("rfc9999-from-xml.md");
        let res_xml = svc
            .call(
                "app_export_ietf_rfc_markdown",
                &json!({
                    "input_path": rfc_xml.display().to_string(),
                    "output_path": out_xml_md.display().to_string(),
                }),
            )
            .expect("RFC .xml import succeeds");
        assert_eq!(res_xml["source_format"], "xml2rfc");
        assert_eq!(res_xml["diagrams_upgraded"], 1);
        assert_eq!(res_xml["references_imported"], 1);
        let xml_md = fs::read_to_string(&out_xml_md).unwrap();
        assert!(xml_md.contains("MUST"));
        assert!(xml_md.contains("[[RFC9052]]"));
        assert!(xml_md.contains("- **Issuer**: Entity signing the payload."));
        assert!(xml_md.contains("| Field | Bits |"));
        assert!(xml_md.contains("> Note: Ed25519 is mandatory to implement."));
        assert!(xml_md.contains("# Appendix A. Examples"));
        assert!(xml_md.contains("```ascii-art"));

        // 3. Vault-wide cross-file impact analysis (REQ / ADR / SCR / FAQ / RFC)
        let vault = dir.path().join("eng-vault");
        fs::create_dir_all(vault.join("faq")).unwrap();
        fs::write(
            vault.join("requirements.md"),
            "# Requirements\n\n| ID | Summary |\n| --- | --- |\n| REQ-001 | Verify COSE signature [[RFC9052]] |\n| REQ-999 | Unused orphan requirement |\n\n```references\n- id: RFC9052\n  kind: normative\n  title: COSE\n```\n",
        )
        .unwrap();
        fs::write(
            vault.join("ui-design.md"),
            "# UI Design\n\n```ui-spec\nscreen_id: SCR-001\nitems:\n  - { id: F-01, label: Name, req: REQ-001 }\n```\n\n```adr\nid: ADR-012\ntitle: Use COSE for REQ-001 and [[RFC9052]]\n```\n\n```gherkin\n@REQ_001\nScenario: Valid signature\n```\n",
        )
        .unwrap();
        fs::write(
            vault.join("faq/FAQ-001.md"),
            "---\nschema: sorane-faq/0.1\nfaq_id: FAQ-001\nquestion: How is SCR-001 protected?\n---\n\nProtected under REQ-001 and [[RFC9999]].\n",
        )
        .unwrap();

        let impact = svc
            .call(
                "app_get_vault_impact",
                &json!({
                    "vault_dir": vault.display().to_string(),
                    "focus_id": "REQ-001",
                }),
            )
            .expect("app_get_vault_impact succeeds");
        let report = &impact["report"];
        assert_eq!(report["file_count"], 3);
        assert!(
            report["unresolved_references"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v == "RFC9999"),
            "RFC9999 should be flagged as unresolved"
        );
        assert!(
            report["orphan_definitions"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v == "REQ-999"),
            "REQ-999 should be flagged as orphan"
        );
        let focus = &report["focus_impact"];
        assert_eq!(focus["focus_id"], "REQ-001");
        assert_eq!(focus["impacted_files"].as_array().unwrap().len(), 3);
        assert!(
            focus["related_ids"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v == "ADR-012")
        );
        assert!(
            focus["summary_markdown"]
                .as_str()
                .unwrap()
                .contains("### Impact Analysis: `REQ-001`")
        );
    }

    #[test]
    fn academic_policy_and_reproducible_mcp_tools_end_to_end() {
        let dir = tempfile::tempdir().unwrap();
        let allow = vec![dir.path().canonicalize().unwrap()];
        let mut svc = Service::new(&allow, false, Limits::default());

        // 1. Academic: Pandoc citations + BibTeX (SIST 02) + Quarto cross-references + DOCX
        let bib_path = dir.path().join("refs.bib");
        fs::write(
            &bib_path,
            r#"@article{knuth1984,
  author = {Knuth, Donald E.},
  title = {Literate Programming},
  journal = {The Computer Journal},
  year = {1984},
  pages = {97--111}
}
@misc{rfc9052,
  author = {Schaad, Jim},
  title = {CBOR Object Signing and Encryption (COSE)},
  year = {2022},
  url = {https://www.rfc-editor.org/rfc/rfc9052}
}"#,
        )
        .unwrap();
        let paper_md = dir.path().join("paper.md");
        fs::write(
            &paper_md,
            "# 再現可能文書の設計\n\n文芸的プログラミング [@knuth1984, p. 99] と電子署名 [@rfc9052] を組み合わせる。\n詳細は @fig:arch および @tbl:perf を参照。\n\nシステム構成図 {#fig:arch}\n\n性能比較表 {#tbl:perf}\n",
        )
        .unwrap();
        let paper_out = dir.path().join("paper-resolved.md");
        let paper_docx = dir.path().join("paper.docx");
        let acad = svc
            .call(
                "app_export_academic_markdown",
                &json!({
                    "input_path": paper_md.display().to_string(),
                    "output_path": paper_out.display().to_string(),
                    "bibtex_path": bib_path.display().to_string(),
                    "citation_style": "sist02",
                    "output_docx_path": paper_docx.display().to_string(),
                }),
            )
            .expect("app_export_academic_markdown succeeds");
        assert_eq!(acad["citations_resolved"], 2);
        assert_eq!(acad["crossrefs_resolved"], 2);
        assert_eq!(acad["bib_entries_loaded"], 2);
        assert!(paper_docx.exists());
        let resolved_paper = fs::read_to_string(&paper_out).unwrap();
        assert!(resolved_paper.contains("1), p. 99"));
        assert!(resolved_paper.contains("図 1"));
        assert!(resolved_paper.contains("表 1"));
        assert!(resolved_paper.contains("## 参考文献"));

        // 2. Legal / Policy: Clause Linter + Two-column Shinkyu DOCX
        let policy_v1 = dir.path().join("policy-v1.md");
        let policy_v2 = dir.path().join("policy-v2.md");
        fs::write(
            &policy_v1,
            "# 情報セキュリティ規程\n\n## 第1条（目的）\n本規程は、{{company_name}} の情報資産を保護する。\n\n## 第3条（監査）\n第1条および第9条に基づき年1回監査を行う。\n",
        )
        .unwrap();
        fs::write(
            &policy_v2,
            "# 情報セキュリティ規程\n\n## 第1条（目的）\n本規程は、ソラネ株式会社の情報資産を保護する。\n\n## 第2条（監査）\n第1条に基づき半期に1回監査を行う。\n",
        )
        .unwrap();

        let lint = svc
            .call(
                "app_get_policy_lint",
                &json!({ "path": policy_v1.display().to_string() }),
            )
            .expect("app_get_policy_lint succeeds");
        assert_eq!(lint["report"]["unresolved_clause_refs"], json!([9]));
        assert_eq!(lint["report"]["unresolved_placeholders"], json!(["company_name"]));
        assert!(lint["report"]["issues"].as_array().unwrap().len() >= 3);

        let shinkyu_docx = dir.path().join("policy-shinkyu.docx");
        let shinkyu = svc
            .call(
                "app_export_policy_shinkyu_docx",
                &json!({
                    "before_path": policy_v1.display().to_string(),
                    "after_path": policy_v2.display().to_string(),
                    "output_path": shinkyu_docx.display().to_string(),
                    "title": "情報セキュリティ規程 新旧対照表",
                }),
            )
            .expect("app_export_policy_shinkyu_docx succeeds");
        assert!(shinkyu["changed_sections"].as_u64().unwrap() >= 2);
        assert!(shinkyu["bytes"].as_u64().unwrap() > 4000);
        assert!(shinkyu_docx.exists());

        // 3. Reproducible Data Report: Live SQL over CSV -> Table + Native Chart + DOCX
        let sales_csv = dir.path().join("monthly.csv");
        fs::write(
            &sales_csv,
            "dept,quarter,amount\nDX,Q1,120\nDX,Q2,180\nSRE,Q1,90\nSRE,Q2,110\n",
        )
        .unwrap();
        let report_md = dir.path().join("monthly-report.md");
        fs::write(
            &report_md,
            concat!(
                "# 四半期実績レポート\n\n",
                "```sql source=\"./monthly.csv\" render=\"table\" title=\"部門別合計\"\n",
                "SELECT dept, SUM(amount) AS total FROM monthly GROUP BY dept ORDER BY total DESC\n",
                "```\n\n",
                "```sql source=\"./monthly.csv\" render=\"chart\" chart_type=\"bar\" title=\"部門別売上推移\"\n",
                "SELECT dept, SUM(amount) AS total FROM monthly GROUP BY dept ORDER BY total DESC\n",
                "```\n",
            ),
        )
        .unwrap();
        let report_out = dir.path().join("monthly-report-rendered.md");
        let report_docx = dir.path().join("monthly-report.docx");
        let rep = svc
            .call(
                "app_export_reproducible_report",
                &json!({
                    "input_path": report_md.display().to_string(),
                    "output_path": report_out.display().to_string(),
                    "output_docx_path": report_docx.display().to_string(),
                }),
            )
            .expect("app_export_reproducible_report succeeds");
        assert_eq!(rep["queries_executed"], 2);
        assert_eq!(rep["tables_rendered"], 1);
        assert_eq!(rep["charts_rendered"], 1);
        assert!(report_docx.exists());
        assert!(rep["docx_bytes"].as_u64().unwrap() > 4000);
        let rendered_text = fs::read_to_string(&report_out).unwrap();
        assert!(rendered_text.contains("| DX | 300 |"));
        assert!(rendered_text.contains("| SRE | 200 |"));
        assert!(rendered_text.contains("```chart"));
    }

    #[test]
    fn oss_manual_and_vault_tasks_mcp_tools_end_to_end() {
        let dir = tempfile::tempdir().unwrap();
        let allow = vec![dir.path().canonicalize().unwrap()];
        let mut svc = Service::new(&allow, false, Limits::default());

        // 1. Keep a Changelog -> Release Notes DOCX
        let changelog_md = dir.path().join("CHANGELOG.md");
        fs::write(
            &changelog_md,
            "# Changelog\n\n## [1.2.0] - 2026-12-08\n### Added\n- Pure-Rust BibTeX & Quarto crossref engine\n### Security\n- Enforce COSE Ed25519 signature check\n",
        )
        .unwrap();
        let release_docx = dir.path().join("release-notes.docx");
        let chg = svc
            .call(
                "app_export_changelog_report",
                &json!({
                    "input_path": changelog_md.display().to_string(),
                    "output_docx_path": release_docx.display().to_string(),
                    "title": "soraneDocs v1.2.0 リリースノート",
                }),
            )
            .expect("app_export_changelog_report succeeds");
        assert_eq!(chg["versions"], 1);
        assert_eq!(chg["entry_count"], 2);
        assert!(release_docx.exists());
        assert!(chg["docx_bytes"].as_u64().unwrap() > 3500);

        // 2. OSS Dialects + <kbd> + Instructor/Student Training Profiles
        let manual_md = dir.path().join("training.md");
        fs::write(
            &manual_md,
            concat!(
                "# 操作演習マニュアル\n\n",
                "保存するには <kbd>Ctrl</kbd>+<kbd>S</kbd> を押します。\n\n",
                ":::message alert\n",
                "本番環境へ直接反映しないでください。\n",
                ":::\n\n",
                ":::answer\n",
                "正解: COSE_Sign1 で署名検証を行う。\n",
                ":::\n\n",
                ":::instructor-only\n",
                "時間配分: ここで 5 分質疑を取る。\n",
                ":::\n",
            ),
        )
        .unwrap();
        let student_md = dir.path().join("training-student.md");
        let student_docx = dir.path().join("training-student.docx");
        let stu = svc
            .call(
                "app_export_manual_profile",
                &json!({
                    "input_path": manual_md.display().to_string(),
                    "output_path": student_md.display().to_string(),
                    "profile": "student",
                    "output_docx_path": student_docx.display().to_string(),
                }),
            )
            .expect("student manual profile succeeds");
        assert_eq!(stu["profile"], "student");
        assert_eq!(stu["containers_converted"], 1);
        assert_eq!(stu["keycaps_converted"], 2);
        assert_eq!(stu["training_blocks_processed"], 2);
        assert!(student_docx.exists());
        let stu_text = fs::read_to_string(&student_md).unwrap();
        assert!(stu_text.contains("`[Ctrl]`+`[S]`"));
        assert!(stu_text.contains("> [!CAUTION]"));
        assert!(stu_text.contains("[ 解答欄 ]"));
        assert!(!stu_text.contains("COSE_Sign1 で署名検証"));
        assert!(!stu_text.contains("5 分質疑"));

        // 3. Vault-wide meeting minutes tasks -> Excel tracker
        let minutes_vault = dir.path().join("minutes-vault");
        fs::create_dir_all(&minutes_vault).unwrap();
        fs::write(
            minutes_vault.join("2026-12-01-kickoff.md"),
            "# キックオフ議事録\n\n- [ ] @tanaka 📅 2026-12-05 セキュリティ要件レビュー #high #security\n- [x] @sato 2026-12-02 初期環境構築 #infra\n",
        )
        .unwrap();
        fs::write(
            minutes_vault.join("2026-12-08-weekly.md"),
            "# 定例議事録\n\n- [ ] @tanaka due:2026-12-20 本番リリース手順書作成 #ops\n",
        )
        .unwrap();
        let tasks_xlsx = dir.path().join("action-items.xlsx");
        let tsk = svc
            .call(
                "app_export_vault_tasks_xlsx",
                &json!({
                    "vault_dir": minutes_vault.display().to_string(),
                    "output_xlsx_path": tasks_xlsx.display().to_string(),
                    "today": "2026-12-08",
                }),
            )
            .expect("app_export_vault_tasks_xlsx succeeds");
        assert!(tasks_xlsx.exists());
        assert_eq!(tsk["report"]["total_tasks"], 3);
        assert_eq!(tsk["report"]["open_tasks"], 2);
        assert_eq!(tsk["report"]["completed_tasks"], 1);
        assert_eq!(tsk["report"]["overdue_tasks"], 1);
        assert_eq!(tsk["report"]["tasks_by_assignee"]["tanaka"], 2);
    }

    #[test]
    fn docx_structured_markdown_migration_mcp_tool_end_to_end() {
        let dir = tempfile::tempdir().unwrap();
        let allow = vec![dir.path().canonicalize().unwrap()];
        let mut svc = Service::new(&allow, false, Limits::default());

        // 1x1 transparent PNG
        let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";
        let legacy_md = format!(
            concat!(
                "**1. システム概要**\n\n",
                "**第1条（目的）**\n\n",
                "本システムは {{--旧仕様--}}{{++新仕様++}} を適用する{{>>Alice: 確認済<<}}。数式 $E = mc^2$。\n\n",
                "| 版数 | 日付 | 作成者 | 変更内容 | 承認 |\n",
                "| --- | --- | --- | --- | --- |\n",
                "| 1.0 | 2026-12-01 | 担当A | 初版作成 | TL |\n\n",
                "| タスク | DX推進課 | 開発チーム | SRE |\n",
                "| --- | --- | --- | --- |\n",
                "| リリース判定 | A | R | C |\n\n",
                "| 用語 | 定義 |\n",
                "| --- | --- |\n",
                "| COSE | CBOR ベースの署名仕様 |\n\n",
                "![architecture](data:image/png;base64,{png})\n"
            ),
            png = png_b64
        );

        let opened = ibis_formats::markdown::open_markdown(legacy_md.into_bytes())
            .expect("open synthetic legacy DOCX source");
        let docx_bytes = opened
            .source
            .save(&opened.presentation, ibis_formats::SaveOptions::default())
            .expect("save synthetic legacy DOCX");
        let docx_path = dir.path().join("legacy-spec.docx");
        fs::write(&docx_path, &docx_bytes).unwrap();

        // 1. Default CriticMarkup migration via unified `app_export_structured_markdown`
        let out_md = dir.path().join("migrated-spec.md");
        let res = svc
            .call(
                "app_export_structured_markdown",
                &json!({
                    "source_path": docx_path.display().to_string(),
                    "output_path": out_md.display().to_string(),
                    "promote_headings": true,
                    "upgrade_tables": true,
                }),
            )
            .expect("app_export_structured_markdown succeeds");

        assert!(res["headings_promoted"].as_u64().unwrap() >= 2, "res={res}");
        let upgraded = res["tables_upgraded"].as_array().unwrap();
        assert!(upgraded.iter().any(|v| v == "rev-history"), "res={res}");
        assert!(upgraded.iter().any(|v| v == "raci"), "res={res}");
        assert!(upgraded.iter().any(|v| v == "terms"), "res={res}");
        assert!(res["critic_substitutions_merged"].as_u64().unwrap() >= 1, "res={res}");
        assert!(res["comments_found"].as_u64().unwrap() >= 1, "res={res}");
        assert!(res["math_expressions_found"].as_u64().unwrap() >= 1, "res={res}");
        assert_eq!(res["images_extracted"], 1, "res={res}");

        let extracted_png = dir.path().join("assets/img-001.png");
        assert!(extracted_png.exists(), "extracted image missing");

        let migrated_text = fs::read_to_string(&out_md).unwrap();
        assert!(migrated_text.contains("## 1. システム概要"), "md={migrated_text}");
        assert!(migrated_text.contains("## 第1条（目的）"), "md={migrated_text}");
        assert!(migrated_text.contains("{~~旧仕様~>新仕様~~}"), "md={migrated_text}");
        assert!(migrated_text.contains("```rev-history"), "md={migrated_text}");
        assert!(migrated_text.contains("```raci"), "md={migrated_text}");
        assert!(migrated_text.contains("```terms"), "md={migrated_text}");
        assert!(migrated_text.contains("assets/img-001.png"), "md={migrated_text}");
        assert!(!migrated_text.contains("data:image/png;base64,"), "base64 must be externalized");

        // 2. Accept tracked changes mode
        let out_accepted = dir.path().join("migrated-accepted.md");
        svc.call(
            "app_export_structured_markdown",
            &json!({
                "source_path": docx_path.display().to_string(),
                "output_path": out_accepted.display().to_string(),
                "track_changes": "accept",
                "promote_headings": true,
                "upgrade_tables": true,
            }),
        )
        .expect("accept mode succeeds");
        let accepted_text = fs::read_to_string(&out_accepted).unwrap();
        assert!(accepted_text.contains("新仕様"), "accepted_text={accepted_text}");
        assert!(!accepted_text.contains("旧仕様"), "accepted_text={accepted_text}");
        assert!(!accepted_text.contains("{--"), "accepted_text={accepted_text}");
    }

    #[test]
    fn sorane_mark_05_ai_markdown_llms_txt_and_lint_profile_mcp_tools() {
        let dir = tempfile::tempdir().unwrap();
        let allow = vec![dir.path().canonicalize().unwrap()];
        let mut svc = Service::new(&allow, false, Limits::default());

        let docs_dir = dir.path().join("vault");
        fs::create_dir_all(&docs_dir).unwrap();
        let guide_path = docs_dir.join("policy-guide.md");
        fs::write(
            &guide_path,
            concat!(
                "---\n",
                "title: Digital Services Guide\n",
                "lang: ja\n",
                "lint_profile: gov-accessible\n",
                "---\n\n",
                "# ガバメントクラウド指針\n\n",
                "### スキップした見出し\n\n",
                ":::internal-only\n",
                "職員限り情報\n",
                ":::\n\n",
                ":::tabs\n",
                ":::tab[CLI]\n",
                "`sorane --export ai-md`\n",
                ":::\n",
                ":::\n\n",
                "```openslo preview\n",
                "apiVersion: openslo/v1\n",
                "kind: SLO\n",
                "metadata:\n",
                "  name: api-availability\n",
                "spec:\n",
                "  service: portal\n",
                "  target: 0.999\n",
                "```\n",
            ),
        )
        .unwrap();

        // 1. sorane-mark 0.5 diagnostics with gov-accessible auto-detection, fix, and SARIF 2.1.0
        let diag = svc
            .call(
                "app_get_spec_diagnostics",
                &json!({
                    "path": guide_path.display().to_string(),
                    "mode": "sorane-mark",
                    "fix": true,
                    "sarif": true,
                }),
            )
            .expect("app_get_spec_diagnostics sorane-mark succeeds");
        assert_eq!(diag["lint_profile"], "gov-accessible");
        assert_eq!(diag["sarif"]["version"], "2.1.0");
        assert!(
            !diag["applied_fixes"].as_array().unwrap().is_empty(),
            "expected heading-level-skip auto-fix: {diag}"
        );
        assert!(
            diag["fixed_markdown"]
                .as_str()
                .unwrap()
                .contains("## スキップした見出し"),
            "{diag}"
        );

        // 2. app_export_ai_markdown strips internal-only, expands openslo & tabs, and estimates tokens
        let ai_out_path = dir.path().join("policy-guide.ai.md");
        let ai_res = svc
            .call(
                "app_export_ai_markdown",
                &json!({
                    "path": guide_path.display().to_string(),
                    "output_path": ai_out_path.display().to_string(),
                }),
            )
            .expect("app_export_ai_markdown succeeds");
        assert!(ai_res["estimated_tokens"].as_u64().unwrap() > 10);
        let ai_text = fs::read_to_string(&ai_out_path).unwrap();
        assert!(!ai_text.contains("職員限り情報"), "{ai_text}");
        assert!(ai_text.contains("ガバメントクラウド指針"), "{ai_text}");
        assert!(ai_text.contains("api-availability"), "{ai_text}");

        // 3. app_export_llms_txt generates llms.txt & llms-full.txt across directory
        let llms_path = dir.path().join("llms.txt");
        let llms_full_path = dir.path().join("llms-full.txt");
        let llms_res = svc
            .call(
                "app_export_llms_txt",
                &json!({
                    "input_dir": docs_dir.display().to_string(),
                    "output_path": llms_path.display().to_string(),
                    "full_output_path": llms_full_path.display().to_string(),
                    "title": "Public Portal Docs",
                    "base_url": "https://docs.sorane.dev",
                }),
            )
            .expect("app_export_llms_txt succeeds");
        assert_eq!(llms_res["entry_count"], 1);
        assert!(llms_res["total_estimated_tokens"].as_u64().unwrap() > 10);
        let llms_txt = fs::read_to_string(&llms_path).unwrap();
        assert!(llms_txt.contains("# Public Portal Docs"), "{llms_txt}");
        assert!(llms_txt.contains("https://docs.sorane.dev/policy-guide.md"), "{llms_txt}");
        let llms_full = fs::read_to_string(&llms_full_path).unwrap();
        assert!(llms_full.contains("api-availability"), "{llms_full}");
        assert!(!llms_full.contains("職員限り情報"), "{llms_full}");
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn sorane_typeset_pdf_and_diagnostics_mcp_tools_end_to_end() {
        let fonts = ibis_formats::typeset::load_auto_fonts();
        if fonts.is_empty() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let mut svc = Service::new(&[dir.path().to_path_buf()], false, Limits::default());

        let md = "# MCP 組版テスト\n\n日本語本文のテストです。\n";
        let md_pdf = dir.path().join("md-out.pdf");
        let export_res = svc
            .call(
                "app_export_typeset_pdf",
                &json!({
                    "source_kind": "markdown",
                    "markdown": md,
                    "output_path": md_pdf.display().to_string(),
                    "page_size": "A4",
                    "writing_mode": "horizontal",
                    "lang": "ja",
                }),
            )
            .expect("app_export_typeset_pdf markdown succeeds");
        assert!(export_res["page_count"].as_u64().unwrap() >= 1);
        assert_eq!(export_res["converged"], true);
        let pdf_bytes = fs::read(&md_pdf).unwrap();
        assert!(pdf_bytes.starts_with(b"%PDF-"));

        let diag_res = svc
            .call(
                "app_get_typeset_diagnostics",
                &json!({
                    "source_kind": "markdown",
                    "markdown": md,
                    "page_size": "A4",
                }),
            )
            .expect("app_get_typeset_diagnostics succeeds");
        assert!(diag_res["page_count"].as_u64().unwrap() >= 1);
        assert_eq!(diag_res["converged"], true);
        assert_eq!(diag_res["error_count"], 0);

        // e-Gov ZIP with XML + XSL -> PDF
        let xml = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\
<?xml-stylesheet type=\"text/xsl\" href=\"notice.xsl\"?>\
<公文書><通知書名称>MCP XSLT 通知書</通知書名称></公文書>"
            .as_bytes();
        let xsl = r#"<?xml version="1.0" encoding="UTF-8"?>
<xsl:stylesheet version="1.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
  <xsl:output method="html"/>
  <xsl:template match="/"><html><body><h1><xsl:value-of select="/公文書/通知書名称"/></h1></body></html></xsl:template>
</xsl:stylesheet>"#
            .as_bytes();
        let mut writer = ibis_ooxml::zip::Writer::new();
        writer
            .add("notice.xml", ibis_ooxml::zip::EntryMeta::new(), xml)
            .unwrap();
        writer
            .add("notice.xsl", ibis_ooxml::zip::EntryMeta::new(), xsl)
            .unwrap();
        let zip_bytes = writer.finish().unwrap();
        let zip_path = dir.path().join("notice.zip");
        fs::write(&zip_path, zip_bytes).unwrap();
        let egov_pdf = dir.path().join("egov-out.pdf");
        let egov_res = svc
            .call(
                "app_export_typeset_pdf",
                &json!({
                    "source_kind": "egov",
                    "path": zip_path.display().to_string(),
                    "output_path": egov_pdf.display().to_string(),
                    "prefer_xslt": true,
                    "lang": "ja",
                }),
            )
            .expect("app_export_typeset_pdf egov succeeds");
        assert!(egov_res["page_count"].as_u64().unwrap() >= 1);
        assert!(fs::read(&egov_pdf).unwrap().starts_with(b"%PDF-"));
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn sorane_typeset_epub_mcp_tool_end_to_end() {
        let dir = tempfile::tempdir().unwrap();
        let mut svc = Service::new(&[dir.path().to_path_buf()], false, Limits::default());

        let md = "# EPUB 出力テスト\n\n日本語と English の混在電子書籍です。\n";
        for (file_name, mode) in [("book-h.epub", "horizontal"), ("book-v.epub", "vertical-rl")] {
            let out_epub = dir.path().join(file_name);
            let res = svc
                .call(
                    "app_export_typeset_epub",
                    &json!({
                        "source_kind": "markdown",
                        "markdown": md,
                        "output_path": out_epub.display().to_string(),
                        "title": "Sorane EPUB Test",
                        "lang": "ja",
                        "publisher": "Sorane",
                        "authors": ["Masano"],
                        "writing_mode": mode,
                    }),
                )
                .unwrap_or_else(|e| panic!("app_export_typeset_epub ({mode}) failed: {e}"));
            assert!(res["bytes"].as_u64().unwrap() > 0);
            let bytes = fs::read(&out_epub).unwrap();
            assert!(ibis_formats::epub::is_epub(&bytes));
            let roundtrip = ibis_formats::epub::to_markdown(&bytes).expect("epub to_markdown");
            assert!(roundtrip.contains("EPUB 出力テスト"), "{roundtrip}");
        }
    }
}
