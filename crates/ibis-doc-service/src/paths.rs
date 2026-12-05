// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! The paths a tool may touch (design 5): under an allowed folder only, by the real path (links followed, `..` gone), with an extension of the
//! documents (or of what an export writes). Nothing is allowed by default.

use std::path::{Path, PathBuf};

use crate::error::ToolError;

/// The extensions of the documents that are opened and saved.
pub const DOCUMENT_EXTENSIONS: &[&str] = &["docx", "docm", "dotx", "xlsx", "xlsm", "pptx", "pptm"];

fn extension_of(path: &Path) -> String {
    path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase()
}

/// Whether `path` is a link whose target is not there (`exists` follows links, so such a link looks absent). Writing to it would create the file where it
/// points, which may be outside the allowed folders: it is refused rather than resolved by its folder.
fn is_dangling_link(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|m| m.file_type().is_symlink()) && !path.exists()
}

/// `path` as a real path inside one of `allow` (`must_exist`: the file is there; else its folder is, and the file name is added to that folder's real path).
pub fn resolve(allow: &[PathBuf], path: &str, extensions: &[&str], must_exist: bool) -> Result<PathBuf, ToolError> {
    if allow.is_empty() {
        return Err(ToolError::new("not_allowed_path", "no folder is allowed: start the server with --allow-dir"));
    }
    if path.is_empty() || path.contains('\0') {
        return Err(ToolError::invalid("path is empty"));
    }
    let given = Path::new(path);
    // A link that leads nowhere is not "a file name that is not there yet": a write to it would make the file where the link points (GitHub issue #334).
    if !given.exists() && std::fs::symlink_metadata(given).is_ok() {
        return Err(ToolError::new("not_allowed_path", format!("{path} is a link that leads nowhere")));
    }
    let real = if must_exist || given.exists() {
        given.canonicalize().map_err(|e| if e.kind() == std::io::ErrorKind::NotFound { ToolError::new("file_not_found", path.to_string()) } else { ToolError::new("not_allowed_path", format!("{path}: {e}")) })?
    } else {
        if is_dangling_link(given) {
            return Err(ToolError::new("not_allowed_path", format!("{path} is a link to a file that does not exist")));
        }
        let name = given.file_name().ok_or_else(|| ToolError::invalid("path has no file name"))?;
        let parent = given.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
        let parent = parent.canonicalize().map_err(|_| ToolError::new("not_allowed_path", format!("the folder of {path} does not exist")))?;
        parent.join(name)
    };
    if !allow.iter().any(|dir| real.starts_with(dir)) {
        return Err(ToolError::new("not_allowed_path", format!("{path} is not under an allowed folder")));
    }
    let extension = extension_of(&real);
    if !extensions.is_empty() && !extensions.iter().any(|e| *e == extension) {
        return Err(ToolError::new("unsupported_format", format!("the extension .{extension} is not one of: {}", extensions.join(", "))));
    }
    Ok(real)
}

/// Resolve an output directory path inside one of `allow` (creating or checking parent existence).
pub fn resolve_output_dir(allow: &[PathBuf], path: &str) -> Result<PathBuf, ToolError> {
    if allow.is_empty() {
        return Err(ToolError::new("not_allowed_path", "no folder is allowed: start the server with --allow-dir"));
    }
    if path.is_empty() || path.contains('\0') {
        return Err(ToolError::invalid("path is empty"));
    }
    let given = Path::new(path);
    let real = if given.exists() {
        given.canonicalize().map_err(|e| ToolError::new("not_allowed_path", format!("{path}: {e}")))?
    } else {
        if is_dangling_link(given) {
            return Err(ToolError::new("not_allowed_path", format!("{path} is a link to a folder that does not exist")));
        }
        let name = given.file_name().ok_or_else(|| ToolError::invalid("path has no directory name"))?;
        let parent = given.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
        let parent = parent.canonicalize().map_err(|_| ToolError::new("not_allowed_path", format!("the parent folder of {path} does not exist")))?;
        parent.join(name)
    };
    if !allow.iter().any(|dir| real.starts_with(dir)) {
        return Err(ToolError::new("not_allowed_path", format!("{path} is not under an allowed folder")));
    }
    Ok(real)
}

/// Where a document is: its real path and the folder it is shown relative to.
pub struct Located {
    pub real: PathBuf,
    /// The allowed folder (or the `folder` argument) the path is under.
    pub base: PathBuf,
}

impl Located {
    /// The path from `base`, with `/` (what a result's `revision.path` says).
    pub fn relative(&self) -> String {
        self.real.strip_prefix(&self.base).map(|r| r.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect::<Vec<_>>().join("/")).unwrap_or_default()
    }
}

/// `path` with `.` and `..` taken out by the text alone.
fn normalized(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// The real path of the part of `path` that exists, and the rest after it as it was written.
fn canonical_so_far(path: &Path) -> PathBuf {
    let mut rest = Vec::new();
    let mut at = path.to_path_buf();
    loop {
        if let Ok(real) = at.canonicalize() {
            return rest.iter().rev().fold(real, |p, name: &std::ffi::OsString| p.join(name));
        }
        match (at.file_name().map(|n| n.to_os_string()), at.parent().map(Path::to_path_buf)) {
            (Some(name), Some(parent)) => {
                rest.push(name);
                at = parent;
            }
            _ => return path.to_path_buf(),
        }
    }
}

/// The path of a document a tool is asked for (design 159, 3.1): an absolute path, or one from `folder` (an allowed folder, or one under it; with none, the only allowed folder).
/// `must_exist` is false for a file that is only in a Git commit.
pub fn locate(allow: &[PathBuf], folder: Option<&str>, path: &str, extensions: &[&str], must_exist: bool) -> Result<Located, ToolError> {
    if allow.is_empty() {
        return Err(ToolError::new("not_allowed_path", "no folder is allowed: start the server with --allow-dir"));
    }
    if path.is_empty() || path.contains('\0') {
        return Err(ToolError::invalid("path is empty"));
    }
    let folder = match folder {
        None => None,
        Some(f) if f.is_empty() || f.contains('\0') => return Err(ToolError::invalid("folder is empty")),
        Some(f) => {
            let real = Path::new(f).canonicalize().map_err(|e| ToolError::new("not_allowed_path", format!("{f}: {e}")))?;
            if !allow.iter().any(|dir| real.starts_with(dir)) {
                return Err(ToolError::new("not_allowed_path", format!("{f} is not an allowed folder")));
            }
            Some(real)
        }
    };
    let given = Path::new(path);
    let joined = if given.is_absolute() {
        given.to_path_buf()
    } else {
        let base = match (&folder, allow) {
            (Some(f), _) => f.clone(),
            (None, [only]) => only.clone(),
            _ => return Err(ToolError::new("ambiguous_folder", "several folders are allowed: say which with folder, or give an absolute path")),
        };
        base.join(given)
    };
    let real = if must_exist {
        // Whether it is there is not said of a path outside the allowed folders.
        if !allow.iter().any(|dir| canonical_so_far(&normalized(&joined)).starts_with(dir)) {
            return Err(ToolError::new("not_allowed_path", format!("{path} is not under an allowed folder")));
        }
        resolve(allow, &joined.to_string_lossy(), extensions, true)?
    } else {
        let real = canonical_so_far(&normalized(&joined));
        if real.ancestors().any(is_dangling_link) {
            return Err(ToolError::new("not_allowed_path", format!("{path} goes through a link to something that does not exist")));
        }
        if !allow.iter().any(|dir| real.starts_with(dir)) {
            return Err(ToolError::new("not_allowed_path", format!("{path} is not under an allowed folder")));
        }
        let extension = extension_of(&real);
        if !extensions.is_empty() && !extensions.iter().any(|e| *e == extension) {
            return Err(ToolError::new("unsupported_format", format!("the extension .{extension} is not one of: {}", extensions.join(", "))));
        }
        real
    };
    if let Some(f) = &folder
        && !real.starts_with(f)
    {
        return Err(ToolError::new("not_allowed_path", format!("{path} is not under the folder {}", f.display())));
    }
    let base = folder.or_else(|| allow.iter().filter(|dir| real.starts_with(dir)).max_by_key(|dir| dir.components().count()).cloned()).unwrap_or_else(|| real.parent().map(Path::to_path_buf).unwrap_or_default());
    Ok(Located { real, base })
}

/// A path as a client is shown it. On Windows `canonicalize` gives the extended-length form (`\\?\C:\dir\file.docx`, a network share `\\?\UNC\host\share`),
/// which a client cannot use as it is: without that prefix (`C:\dir\file.docx`, `\\host\share`). What is not in that form is as it is.
pub fn shown(path: &Path) -> String {
    strip_extended_prefix(&path.to_string_lossy())
}

fn strip_extended_prefix(text: &str) -> String {
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = text.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        text.to_string()
    }
}

/// The folders the server was given, as real paths.
pub fn canonical_dirs(dirs: &[PathBuf]) -> Vec<PathBuf> {
    dirs.iter().filter_map(|d| d.canonicalize().ok()).collect()
}

/// The sum of the uncompressed sizes the zip's central directory says (what opening the file would expand to), or `None` for what is not a zip. A zip whose directory cannot be
/// read to the end counts as the largest size there is (the safe side: it is not opened as if it were small). ZIP64 (the end record's 0xFFFF and 0xFFFFFFFF, the ZIP64 end record
/// and the extra field of id 1 for a size) and a zip with data in front of it (the recorded offsets are from the start of the zip, not of the file) are read too; every sum of
/// offsets is checked (a 32-bit target would overflow and panic) (GitHub issue #336).
pub fn expanded_size(data: &[u8]) -> Option<u64> {
    let u16_at = |at: usize| data.get(at..at.checked_add(2)?).map(|b| u16::from_le_bytes([b[0], b[1]]) as u64);
    let u32_at = |at: usize| data.get(at..at.checked_add(4)?).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as u64);
    let u64_at = |at: usize| data.get(at..at.checked_add(8)?).map(|b| u64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]));
    const SAFE: Option<u64> = Some(u64::MAX);
    let search_from = data.len().checked_sub(22)?;
    let end = (search_from.saturating_sub(65535)..=search_from).rev().find(|&i| data.get(i..i + 4) == Some(&[0x50, 0x4b, 0x05, 0x06][..]))?;
    let (mut count, mut size, mut offset) = (u16_at(end + 10), u32_at(end + 12), u32_at(end + 16));
    // Where the directory ends: the end record, or the ZIP64 end record before it.
    let mut directory_end = end;
    let zip64 = count == Some(0xFFFF) || size == Some(0xFFFF_FFFF) || offset == Some(0xFFFF_FFFF);
    if zip64 {
        // The locator (20 bytes) just before the end record tells where the ZIP64 end record is (also from the start of the zip: the prefix is found below).
        let Some(locator) = end.checked_sub(20).filter(|l| data.get(*l..*l + 4) == Some(&[0x50, 0x4b, 0x06, 0x07][..])) else { return SAFE };
        let Some(recorded) = u64_at(locator + 8).and_then(|o| usize::try_from(o).ok()) else { return SAFE };
        // The record is where the locator says, or (a prefix) the one right before the locator.
        let found = [Some(recorded), locator.checked_sub(56)].into_iter().flatten().find(|at| data.get(*at..at.saturating_add(4)) == Some(&[0x50, 0x4b, 0x06, 0x06][..]));
        let Some(record) = found else { return SAFE };
        count = u64_at(record + 32);
        size = u64_at(record + 40);
        offset = u64_at(record + 48);
        directory_end = record;
    }
    let (Some(count), Some(size), Some(offset)) = (count, size, offset) else { return SAFE };
    // The directory is where it says, or (data in front of the zip) the directory's size before where it ends.
    let central = |at: usize| data.get(at..at.saturating_add(4)) == Some(&[0x50, 0x4b, 0x01, 0x02][..]);
    let recorded = usize::try_from(offset).ok().filter(|at| central(*at));
    let Some(mut at) = recorded.or_else(|| usize::try_from(size).ok().and_then(|s| directory_end.checked_sub(s)).filter(|at| central(*at))) else { return if count == 0 { Some(0) } else { SAFE } };
    let mut total = 0u64;
    for _ in 0..count {
        if !central(at) {
            return SAFE;
        }
        let (Some(name), Some(extra), Some(comment), Some(mut expanded)) = (u16_at(at + 28), u16_at(at + 30), u16_at(at + 32), u32_at(at + 24)) else { return SAFE };
        let (compressed_max, offset_max) = (u32_at(at + 20) == Some(0xFFFF_FFFF), u32_at(at + 42) == Some(0xFFFF_FFFF));
        if expanded == 0xFFFF_FFFF {
            // The real size is in the extra field of id 1 (its first number; the next ones are the compressed size and the offset, when theirs are the maximum too).
            let Some(mut field) = at.checked_add(46).and_then(|n| n.checked_add(name as usize)) else { return SAFE };
            let Some(stop) = field.checked_add(extra as usize) else { return SAFE };
            let mut real = None;
            while field + 4 <= stop {
                let (Some(id), Some(length)) = (u16_at(field), u16_at(field + 2)) else { break };
                if id == 1 {
                    real = u64_at(field + 4);
                    break;
                }
                let Some(next) = field.checked_add(4).and_then(|n| n.checked_add(length as usize)) else { break };
                field = next;
            }
            let _ = (compressed_max, offset_max);
            let Some(size) = real else { return SAFE };
            expanded = size;
        }
        total = total.saturating_add(expanded);
        let Some(next) = at.checked_add(46).and_then(|n| n.checked_add(name as usize)).and_then(|n| n.checked_add(extra as usize)).and_then(|n| n.checked_add(comment as usize)) else { return SAFE };
        at = next;
    }
    Some(total)
}

#[cfg(test)]
mod tests {
    use super::expanded_size;
    use super::strip_extended_prefix as strip;

    /// A one-entry stored zip whose entry says `size` (ZIP64 when `zip64`), after `prefix` bytes.
    fn zip(prefix: usize, size: u64, zip64: bool) -> Vec<u8> {
        let mut out = vec![0u8; prefix];
        let local = out.len() as u64;
        out.extend_from_slice(&[0x50, 0x4b, 0x03, 0x04]);
        out.extend_from_slice(&[0; 22]);
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.push(b'a');
        let cd = out.len() as u64;
        out.extend_from_slice(&[0x50, 0x4b, 0x01, 0x02]);
        out.extend_from_slice(&[0; 16]);
        out.extend_from_slice(&0u32.to_le_bytes()); // compressed
        out.extend_from_slice(&(if zip64 { 0xFFFF_FFFF } else { size as u32 }).to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes()); // name
        out.extend_from_slice(&(if zip64 { 12u16 } else { 0 }).to_le_bytes()); // extra
        out.extend_from_slice(&[0; 10]); // comment, disk, attributes
        out.extend_from_slice(&(local as u32).to_le_bytes());
        out.push(b'a');
        if zip64 {
            out.extend_from_slice(&1u16.to_le_bytes());
            out.extend_from_slice(&8u16.to_le_bytes());
            out.extend_from_slice(&size.to_le_bytes());
        }
        let cd_size = out.len() as u64 - cd;
        // The offsets are written as if there were no prefix (a self-extracting stub).
        let cd_offset = cd - prefix as u64;
        if zip64 {
            let record = out.len() as u64;
            out.extend_from_slice(&[0x50, 0x4b, 0x06, 0x06]);
            out.extend_from_slice(&44u64.to_le_bytes());
            out.extend_from_slice(&[0; 4]);
            out.extend_from_slice(&[0; 8]);
            out.extend_from_slice(&1u64.to_le_bytes());
            out.extend_from_slice(&1u64.to_le_bytes());
            out.extend_from_slice(&cd_size.to_le_bytes());
            out.extend_from_slice(&cd_offset.to_le_bytes());
            out.extend_from_slice(&[0x50, 0x4b, 0x06, 0x07, 0, 0, 0, 0]);
            out.extend_from_slice(&(record - prefix as u64).to_le_bytes());
            out.extend_from_slice(&1u32.to_le_bytes());
        }
        out.extend_from_slice(&[0x50, 0x4b, 0x05, 0x06, 0, 0, 0, 0]);
        let n: u16 = if zip64 { 0xFFFF } else { 1 };
        out.extend_from_slice(&n.to_le_bytes());
        out.extend_from_slice(&n.to_le_bytes());
        out.extend_from_slice(&(if zip64 { 0xFFFF_FFFF } else { cd_size as u32 }).to_le_bytes());
        out.extend_from_slice(&(if zip64 { 0xFFFF_FFFF } else { cd_offset as u32 }).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }

    #[test]
    fn the_expanded_size_is_read_from_plain_zip64_and_prefixed_archives() {
        assert_eq!(super::expanded_size(&zip(0, 1234, false)), Some(1234));
        assert_eq!(super::expanded_size(&zip(0, 50 << 30, true)), Some(50 << 30));
        assert_eq!(super::expanded_size(&zip(100, 1234, false)), Some(1234));
        assert_eq!(super::expanded_size(&zip(100, 50 << 30, true)), Some(50 << 30));
        assert_eq!(super::expanded_size(b"not a zip at all, just some bytes here"), None);
        // A broken directory does not panic.
        let mut broken = zip(0, 1, false);
        let n = broken.len();
        broken[n - 6..n - 2].copy_from_slice(&u32::MAX.to_le_bytes());
        broken[n - 12..n - 10].copy_from_slice(&u16::MAX.to_le_bytes());
        let _ = super::expanded_size(&broken);
    }

    #[cfg(unix)]
    #[test]
    fn a_dangling_link_in_an_allowed_folder_is_not_a_way_out() {
        let allowed = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let allow = super::canonical_dirs(&[allowed.path().to_path_buf()]);
        let link = allowed.path().join("out.docx");
        std::os::unix::fs::symlink(outside.path().join("escaped.docx"), &link).unwrap();
        let err = super::resolve(&allow, &link.to_string_lossy(), super::DOCUMENT_EXTENSIONS, false).unwrap_err();
        assert_eq!(err.code, "not_allowed_path");
        let dir_link = allowed.path().join("outdir");
        std::os::unix::fs::symlink(outside.path().join("escaped"), &dir_link).unwrap();
        assert_eq!(super::resolve_output_dir(&allow, &dir_link.to_string_lossy()).unwrap_err().code, "not_allowed_path");
        assert_eq!(super::locate(&allow, None, "out.docx", super::DOCUMENT_EXTENSIONS, false).err().map(|e| e.code), Some("not_allowed_path"));
        // A plain new file next to it is still fine.
        let fresh = allowed.path().join("new.docx");
        assert!(super::resolve(&allow, &fresh.to_string_lossy(), super::DOCUMENT_EXTENSIONS, false).is_ok());
        assert!(!outside.path().join("escaped.docx").exists());
    }

    #[test]
    fn the_extended_length_prefix_of_windows_is_not_shown() {
        assert_eq!(strip(r"\\?\C:\Users\me\a.docx"), r"C:\Users\me\a.docx");
        assert_eq!(strip(r"\\?\UNC\host\share\a.docx"), r"\\host\share\a.docx");
        assert_eq!(strip(r"C:\Users\me\a.docx"), r"C:\Users\me\a.docx");
        assert_eq!(strip("/Users/me/a.docx"), "/Users/me/a.docx");
    }
}
