// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! MCP / doc-service tools for inspecting and extracting entries/attachments
//! from `.zip` (including Shift_JIS filenames), `.lzh`, `.7z`, `.eml`, `.msg`,
//! `.mbox`, and `.dat` (TNEF / winmail.dat) without manual unpacking.

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};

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

    let out_dir = paths::resolve_output_dir(&service.allow_dirs, out_dir_raw)?;
    fs::create_dir_all(&out_dir)
        .map_err(|e| ToolError::new("internal", format!("{}: {e}", out_dir.display())))?;

    let mut written = Vec::with_capacity(selected.len());
    for entry in selected {
        let Some(safe_rel) = archive::sanitize_rel_path(&entry.path) else {
            continue;
        };
        // Folders inside the archive (`docs/a.txt`) are made under the output folder first: `paths::resolve` needs the folder of the file to be
        // there. Any extension (or none, `README`) is written, as the entry is.
        let dest = out_dir.join(&safe_rel);
        if let Some(parent) = dest.parent() {
            create_dirs_within(&service.allow_dirs, &out_dir, parent)?;
        }
        let resolved = paths::resolve(&service.allow_dirs, &dest.display().to_string(), &[], false)?;
        write_new_entry(&resolved, &entry.bytes)?;
        written.push(json!({
            "entry": entry.path,
            "written": resolved.display().to_string(),
            "bytes": entry.bytes.len(),
        }));
    }

    Ok(json!({ "extracted": written }))
}

/// Write an extracted member without following or replacing an existing path.
/// Archive extraction is a copy operation: a pre-existing file, a symlink, or
/// two archive names that normalize to the same destination must never be
/// overwritten by later input.
fn write_new_entry(output: &Path, bytes: &[u8]) -> Result<(), ToolError> {
    let io_error = |error| ToolError::new("internal", format!("{}: {error}", output.display()));
    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    {
        let parent = output
            .parent()
            .ok_or_else(|| ToolError::invalid("Invalid output path"))?;
        let mut staged = tempfile::NamedTempFile::new_in(parent).map_err(io_error)?;
        staged.write_all(bytes).map_err(io_error)?;
        staged.persist_noclobber(output).map_err(|error| {
            ToolError::invalid(format!(
                "{} already exists: {}",
                output.display(),
                error.error
            ))
        })?;
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        let mut file = fs::File::create_new(output).map_err(io_error)?;
        if let Err(error) = file.write_all(bytes) {
            drop(file);
            let _ = fs::remove_file(output);
            return Err(io_error(error));
        }
    }
    Ok(())
}

/// Make the folders from `base` (a real path in an allowed folder) down to `dir`, one at a time, refusing a folder whose real path (through a
/// link already there) is not under an allowed folder, so that no folder is made outside them.
fn create_dirs_within(allow: &[PathBuf], base: &Path, dir: &Path) -> Result<(), ToolError> {
    let rel = dir.strip_prefix(base).map_err(|_| ToolError::new("not_allowed_path", format!("{} is outside the output folder", dir.display())))?;
    let mut at = base.to_path_buf();
    for part in rel.components() {
        at.push(part);
        if !at.exists() {
            if at.symlink_metadata().is_ok() {
                return Err(ToolError::new("not_allowed_path", format!("{} is a link to a folder that does not exist", at.display())));
            }
            fs::create_dir(&at).map_err(|e| ToolError::new("internal", format!("{}: {e}", at.display())))?;
        }
        let real = at.canonicalize().map_err(|e| ToolError::new("not_allowed_path", format!("{}: {e}", at.display())))?;
        if !real.is_dir() || !allow.iter().any(|a| real.starts_with(a)) {
            return Err(ToolError::new("not_allowed_path", format!("{} is not a folder under an allowed folder", at.display())));
        }
        at = real;
    }
    Ok(())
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

    fn crc32(data: &[u8]) -> u32 {
        let mut crc = 0xFFFF_FFFFu32;
        for &b in data {
            crc ^= u32::from(b);
            for _ in 0..8 {
                crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
            }
        }
        !crc
    }

    /// A ZIP of `files` (stored, no compression).
    fn stored_zip(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut central = Vec::new();
        for (name, data) in files {
            let offset = out.len() as u32;
            let crc = crc32(data);
            let header = |sig: u32, central: bool| {
                let mut h = Vec::new();
                h.extend_from_slice(&sig.to_le_bytes());
                if central {
                    h.extend_from_slice(&20u16.to_le_bytes());
                }
                h.extend_from_slice(&20u16.to_le_bytes()); // version needed
                h.extend_from_slice(&0u16.to_le_bytes()); // flags
                h.extend_from_slice(&0u16.to_le_bytes()); // stored
                h.extend_from_slice(&0u32.to_le_bytes()); // time, date
                h.extend_from_slice(&crc.to_le_bytes());
                h.extend_from_slice(&(data.len() as u32).to_le_bytes());
                h.extend_from_slice(&(data.len() as u32).to_le_bytes());
                h.extend_from_slice(&(name.len() as u16).to_le_bytes());
                h.extend_from_slice(&0u16.to_le_bytes()); // extra
                if central {
                    h.extend_from_slice(&[0u8; 6]); // comment, disk, internal attrs
                    h.extend_from_slice(&0u32.to_le_bytes()); // external attrs
                    h.extend_from_slice(&offset.to_le_bytes());
                }
                h.extend_from_slice(name.as_bytes());
                h
            };
            out.extend_from_slice(&header(0x0403_4b50, false));
            out.extend_from_slice(data);
            central.extend_from_slice(&header(0x0201_4b50, true));
        }
        let cd_offset = out.len() as u32;
        out.extend_from_slice(&central);
        out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        out.extend_from_slice(&[0u8; 4]);
        out.extend_from_slice(&(files.len() as u16).to_le_bytes());
        out.extend_from_slice(&(files.len() as u16).to_le_bytes());
        out.extend_from_slice(&(central.len() as u32).to_le_bytes());
        out.extend_from_slice(&cd_offset.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }

    #[test]
    fn tools_archive_extracts_entries_in_folders_and_without_extension() {
        let dir = tempfile::tempdir().unwrap();
        let zip = dir.path().join("bundle.zip");
        fs::write(&zip, stored_zip(&[("docs/sub/a.txt", b"alpha"), ("README", b"readme"), ("../escape.txt", b"x")])).unwrap();
        let out_dir = dir.path().join("out");

        let mut svc = Service::new(&[dir.path().canonicalize().unwrap()], false, Limits::default());
        let ext = extract_entry(&mut svc, &json!({"path": zip.to_str().unwrap(), "output_dir": out_dir.to_str().unwrap()})).unwrap();
        assert_eq!(ext["extracted"].as_array().unwrap().len(), 3, "{ext}");
        assert_eq!(fs::read(out_dir.join("docs/sub/a.txt")).unwrap(), b"alpha");
        assert_eq!(fs::read(out_dir.join("README")).unwrap(), b"readme");
        // `..` is dropped: the entry lands inside the output folder.
        assert_eq!(fs::read(out_dir.join("escape.txt")).unwrap(), b"x");
        assert!(!dir.path().join("escape.txt").exists());
    }

    #[test]
    fn tools_archive_never_replaces_an_existing_file() {
        let dir = tempfile::tempdir().unwrap();
        let zip = dir.path().join("bundle.zip");
        fs::write(&zip, stored_zip(&[("report.txt", b"archive")])).unwrap();
        let out_dir = dir.path().join("out");
        fs::create_dir_all(&out_dir).unwrap();
        let existing = out_dir.join("report.txt");
        fs::write(&existing, b"keep").unwrap();

        let mut svc = Service::new(
            &[dir.path().canonicalize().unwrap()],
            false,
            Limits::default(),
        );
        let err = extract_entry(
            &mut svc,
            &json!({"path": zip.to_str().unwrap(), "output_dir": out_dir.to_str().unwrap()}),
        )
        .unwrap_err();
        assert!(err.message.contains("already exists"), "{err:?}");
        assert_eq!(fs::read(existing).unwrap(), b"keep");
    }

    #[test]
    fn tools_archive_rejects_normalized_name_collisions() {
        let dir = tempfile::tempdir().unwrap();
        let zip = dir.path().join("bundle.zip");
        let archive_bytes = stored_zip(&[("report.txt", b"first"), ("../report.txt", b"second")]);
        let first_entry = match read_container(&zip, &archive_bytes).unwrap() {
            ContainerKind::Archive(entries) => entries[0].bytes.clone(),
            ContainerKind::Email(_) => unreachable!(),
        };
        fs::write(&zip, archive_bytes).unwrap();
        let out_dir = dir.path().join("out");

        let mut svc = Service::new(
            &[dir.path().canonicalize().unwrap()],
            false,
            Limits::default(),
        );
        let err = extract_entry(
            &mut svc,
            &json!({"path": zip.to_str().unwrap(), "output_dir": out_dir.to_str().unwrap()}),
        )
        .unwrap_err();
        assert!(err.message.contains("already exists"), "{err:?}");
        assert_eq!(fs::read(out_dir.join("report.txt")).unwrap(), first_entry);
    }

    #[cfg(unix)]
    #[test]
    fn tools_archive_does_not_make_folders_through_a_link_outside() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let zip = dir.path().join("bundle.zip");
        fs::write(&zip, stored_zip(&[("docs/new/a.txt", b"alpha")])).unwrap();
        let out_dir = dir.path().join("out");
        fs::create_dir_all(&out_dir).unwrap();
        std::os::unix::fs::symlink(outside.path(), out_dir.join("docs")).unwrap();

        let mut svc = Service::new(&[dir.path().canonicalize().unwrap()], false, Limits::default());
        let err = extract_entry(&mut svc, &json!({"path": zip.to_str().unwrap(), "output_dir": out_dir.to_str().unwrap()})).unwrap_err();
        assert!(format!("{err:?}").contains("not_allowed_path"), "{err:?}");
        assert!(!outside.path().join("new").exists());
    }
}
