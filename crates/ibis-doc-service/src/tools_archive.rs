// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! MCP / doc-service tools for inspecting and extracting entries/attachments
//! from `.zip` (including Shift_JIS filenames), `.lzh`, `.7z`, `.eml`, `.msg`,
//! `.mbox`, and `.dat` (TNEF / winmail.dat) without manual unpacking.

use std::fs;
use std::path::PathBuf;

use ibis_formats::archive::{self, ArchiveEntry};
use ibis_formats::email;
use serde_json::{Value, json};

use crate::catalog::{Access, Tool, object, string};
use crate::paths;
use crate::service::Args;
use crate::{Service, ToolError};

const ARCHIVE_AND_EMAIL_EXTS: &[&str] = &["zip", "lzh", "7z", "eml", "msg", "mbox", "dat"];

enum ContainerKind {
    Email(email::ParsedEmail),
    Archive(Vec<ArchiveEntry>),
}

fn read_container(path: &std::path::Path, bytes: &[u8]) -> Result<ContainerKind, ToolError> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if matches!(ext.as_str(), "eml" | "msg" | "mbox" | "dat") || email::is_email(bytes) {
        let parsed = email::parse(bytes).map_err(|e| ToolError::invalid(e.to_string()))?;
        Ok(ContainerKind::Email(parsed))
    } else {
        let entries = archive::extract(bytes).map_err(|e| ToolError::invalid(e.to_string()))?;
        Ok(ContainerKind::Archive(entries))
    }
}

fn list_entries(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let path = paths::resolve(
        &service.allow_dirs,
        args.str_arg("path")?,
        ARCHIVE_AND_EMAIL_EXTS,
        true,
    )?;
    let bytes =
        fs::read(&path).map_err(|e| ToolError::invalid(format!("{}: {e}", path.display())))?;

    match read_container(&path, &bytes)? {
        ContainerKind::Email(parsed) => {
            let atts: Vec<Value> = parsed
                .attachments
                .iter()
                .map(|a| json!({ "path": a.path, "bytes": a.bytes.len() }))
                .collect();
            let body_preview: String = parsed.body.chars().take(1000).collect();
            Ok(json!({
                "kind": "email",
                "subject": parsed.subject,
                "from": parsed.from,
                "to": parsed.to,
                "date": parsed.date,
                "body_preview": body_preview,
                "entries": atts,
            }))
        }
        ContainerKind::Archive(entries) => {
            let list: Vec<Value> = entries
                .iter()
                .map(|e| json!({ "path": e.path, "bytes": e.bytes.len() }))
                .collect();
            Ok(json!({
                "kind": "archive",
                "entry_count": list.len(),
                "entries": list,
            }))
        }
    }
}

fn extract_entry(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let path = paths::resolve(
        &service.allow_dirs,
        args.str_arg("path")?,
        ARCHIVE_AND_EMAIL_EXTS,
        true,
    )?;
    let out_dir_raw = args.str_arg("output_dir")?;
    let target_entry = args.opt_str("entry_path")?;

    let bytes =
        fs::read(&path).map_err(|e| ToolError::invalid(format!("{}: {e}", path.display())))?;
    let entries = match read_container(&path, &bytes)? {
        ContainerKind::Email(parsed) => parsed.attachments,
        ContainerKind::Archive(entries) => entries,
    };

    let selected: Vec<&ArchiveEntry> = if let Some(target) = target_entry {
        entries.iter().filter(|e| e.path == target).collect()
    } else {
        entries.iter().collect()
    };

    if selected.is_empty() {
        return Err(ToolError::invalid("no matching archive/attachment entries found"));
    }

    let mut written = Vec::with_capacity(selected.len());
    for entry in selected {
        let Some(safe_rel) = archive::sanitize_rel_path(&entry.path) else {
            continue;
        };
        let dest = PathBuf::from(out_dir_raw).join(&safe_rel);
        let dest_ext = dest
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("bin");
        let resolved = paths::resolve(
            &service.allow_dirs,
            &dest.display().to_string(),
            &[dest_ext],
            false,
        )?;
        if let Some(parent) = resolved.parent() {
            let _ = fs::create_dir_all(parent);
        }
        fs::write(&resolved, &entry.bytes)
            .map_err(|e| ToolError::new("internal", format!("{}: {e}", resolved.display())))?;
        written.push(json!({
            "entry": entry.path,
            "written": resolved.display().to_string(),
            "bytes": entry.bytes.len(),
        }));
    }

    Ok(json!({ "extracted": written }))
}

pub(crate) fn tools() -> Vec<Tool> {
    vec![
        Tool {
            name: "archive_list_entries",
            description: "List entries/attachments inside a .zip (Shift_JIS/UTF-8), .lzh, .7z, .eml, .msg, .mbox, or .dat (winmail.dat) file without extracting to disk, including email headers/body preview.",
            access: Access::Read,
            returns_content: true,
            schema: &|| object(&[("path", string("Readable archive or email file path."))], &["path"]),
            run: list_entries,
        },
        Tool {
            name: "archive_extract_entry",
            description: "Safely extract one entry (or all entries) from a .zip, .lzh, .7z, .eml, .msg, .mbox, or .dat file into an allowed output directory.",
            access: Access::File,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        ("path", string("Readable archive or email file path.")),
                        ("output_dir", string("Destination directory under allowed folders.")),
                        ("entry_path", string("Optional specific entry/attachment path to extract (default: extract all).")),
                    ],
                    &["path", "output_dir"],
                )
            },
            run: extract_entry,
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Limits;

    #[test]
    fn tools_archive_lists_and_extracts_eml_attachment() {
        let dir = tempfile::tempdir().unwrap();
        let eml = dir.path().join("notice.eml");
        let out_dir = dir.path().join("out");
        fs::create_dir_all(&out_dir).unwrap();

        let raw_eml = b"From: sender@city.example.jp\r\nTo: clerk@city.example.jp\r\nSubject: Test Notice\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"B1\"\r\n\r\n--B1\r\nContent-Type: text/plain; charset=UTF-8\r\n\r\nHello clerk.\r\n--B1\r\nContent-Type: text/csv; name=\"roster.csv\"\r\nContent-Disposition: attachment; filename=\"roster.csv\"\r\n\r\na,b\r\n1,2\r\n--B1--\r\n";
        fs::write(&eml, raw_eml).unwrap();

        let mut svc = Service::new(&[dir.path().to_path_buf()], false, Limits::default());
        let listed = list_entries(&mut svc, &json!({"path": eml.to_str().unwrap()})).unwrap();
        assert_eq!(listed["kind"], "email");
        assert_eq!(listed["subject"], "Test Notice");
        assert_eq!(listed["entries"][0]["path"], "roster.csv");

        let ext = extract_entry(
            &mut svc,
            &json!({
                "path": eml.to_str().unwrap(),
                "output_dir": out_dir.to_str().unwrap(),
                "entry_path": "roster.csv",
            }),
        )
        .unwrap();
        assert_eq!(ext["extracted"][0]["entry"], "roster.csv");
        assert!(out_dir.join("roster.csv").exists());
    }
}
