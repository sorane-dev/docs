// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Recently opened files, most recent first, for ファイル > 履歴.
//!
//! Kept in a text file with one path per line, under the user's application
//! data directory (`~/Library/Application Support/ibisOffice/recent-files.txt`
//! on Apple platforms). Paths inside the iOS data container are stored relative
//! to that container, which can move across app updates. A missing or unreadable
//! file is an empty list; a failed write is logged and otherwise ignored.

use std::path::{Component, Path, PathBuf};

/// How many files the list keeps.
pub(crate) const MAX_RECENT: usize = 20;

const IOS_CONTAINER_PREFIX: &str = "ios-container:";

/// Where the list is stored, if the user's data directory is known.
fn store_path() -> Option<PathBuf> {
    let base = crate::app_data::base();
    Some(base?.join("ibisOffice").join("recent-files.txt"))
}

/// The stored list; empty if there is none or it cannot be read.
pub fn load() -> Vec<PathBuf> {
    let Some(store) = store_path() else { return Vec::new() };
    let Ok(text) = std::fs::read_to_string(store) else { return Vec::new() };
    // (A list stored with the extended-length form of Windows paths is read in the plain one.)
    parse(&text, ios_container().as_deref())
        .iter()
        .map(|path| crate::plain_path::plain(path))
        .collect()
}

/// For the scenarios (the scenarios' own data folder): each starts with no file opened lately (what an earlier scenario opened or saved is a card in the next start window,
/// and a card takes the mouse events of its place: the hover of `start_window_k0131_*` never reached the window's root).
pub fn reset_for_test() {
    if let Some(store) = store_path() {
        let _ = std::fs::remove_file(store);
    }
}

/// Put `path` first in the stored list and return the new list.
pub fn add(path: &Path) -> Vec<PathBuf> {
    if should_omit_from_recent(path, None, false) {
        return load();
    }
    let mut list = load();
    // The absolute path, so the same file opened from different working
    // directories is one entry.
    let path = crate::plain_path::canonical(path).unwrap_or_else(|_| path.to_path_buf());
    push(&mut list, path);
    save(&list);
    list
}

/// Remove only the history entry; never delete the user's file.
pub(crate) fn remove(path: &Path) -> Vec<PathBuf> {
    let mut list=load();
    list.retain(|entry|entry!=path);
    save(&list);
    list
}

/// Remove every entry from recent-files history without deleting any files on disk.
pub fn clear() -> Vec<PathBuf> {
    save(&[]);
    Vec::new()
}

fn save(list: &[PathBuf]) {
    let Some(store) = store_path() else { return };
    let text = serialize(list, ios_container().as_deref());
    let result = match store.parent() {
        Some(dir) => std::fs::create_dir_all(dir).and_then(|()| std::fs::write(&store, text)),
        None => std::fs::write(&store, text),
    };
    if let Err(err) = result {
        log::warn!("{}: {err}", store.display());
    }
}

fn ios_container() -> Option<PathBuf> {
    #[cfg(target_os = "ios")]
    {
        let home = std::env::var_os("HOME").filter(|path| !path.is_empty())?;
        crate::plain_path::canonical(Path::new(&home)).ok()
    }
    #[cfg(not(target_os = "ios"))]
    None
}

fn serialize(list: &[PathBuf], ios_container: Option<&Path>) -> String {
    let mut text = String::new();
    for path in list {
        let relative = ios_container
            .and_then(|container| path.strip_prefix(container).ok())
            .filter(|path| is_container_relative(path));
        if let Some(relative) = relative {
            text.push_str(IOS_CONTAINER_PREFIX);
            text.push_str(&relative.to_string_lossy());
        } else {
            text.push_str(&path.to_string_lossy());
        }
        text.push('\n');
    }
    text
}

fn parse(text: &str, ios_container: Option<&Path>) -> Vec<PathBuf> {
    let mut list = Vec::new();
    for line in text.lines().rev().filter(|line| !line.trim().is_empty()) {
        let path = match ios_container {
            Some(container) => resolve_ios_path(line, container),
            None => Some(PathBuf::from(line)),
        };
        if let Some(path) = path {
            push(&mut list, path);
        }
    }
    list
}

fn resolve_ios_path(line: &str, container: &Path) -> Option<PathBuf> {
    if let Some(relative) = line.strip_prefix(IOS_CONTAINER_PREFIX) {
        let relative = Path::new(relative);
        return is_container_relative(relative).then(|| container.join(relative));
    }
    let path = PathBuf::from(line);
    Some(rebase_legacy_ios_path(&path, container).unwrap_or(path))
}

fn is_container_relative(path: &Path) -> bool {
    !path.as_os_str().is_empty()
        && path.components().all(|part| matches!(part, Component::Normal(_)))
}

/// An update can give the iOS data container a new UUID while keeping its contents.
fn rebase_legacy_ios_path(path: &Path, container: &Path) -> Option<PathBuf> {
    let app_containers = container.parent()?;
    let mut parts = path.strip_prefix(app_containers).ok()?.components();
    let Component::Normal(old_id) = parts.next()? else { return None };
    let relative = parts.as_path();
    if old_id == container.file_name()?
        || !is_container_relative(relative)
        || !is_container_id(old_id.to_str()?)
        || path.is_file()
    {
        return None;
    }
    let relocated = crate::plain_path::canonical(&container.join(relative)).ok()?;
    (relocated.starts_with(container) && relocated.is_file()).then_some(relocated)
}

fn is_container_id(id: &str) -> bool {
    let mut groups = id.split('-');
    [8, 4, 4, 4, 12].into_iter().all(|len| {
        groups.next().is_some_and(|group| {
            group.len() == len && group.bytes().all(|byte| byte.is_ascii_hexdigit())
        })
    }) && groups.next().is_none()
}

/// Move or insert `path` at the front, keeping at most [`MAX_RECENT`] entries.
fn push(list: &mut Vec<PathBuf>, path: PathBuf) {
    // A path with a line break cannot be stored one per line.
    if path.to_string_lossy().contains(['\n', '\r']) {
        return;
    }
    list.retain(|p| *p != path);
    list.insert(0, path);
    list.truncate(MAX_RECENT);
}

/// Returns `true` when `path` should never be added to recent-files history
/// (encrypted `.age`/`.gpg`/`.pgp` containers, `Restricted` / `読後廃棄` / `持出禁止` /
/// `機密性3` / `TLP:RED` labels or filename prefixes).
pub(crate) fn should_omit_from_recent(
    path: &std::path::Path,
    label: Option<&ibis_formats::sensitivity::SensitivityLabel>,
    opened_from_encrypted_envelope: bool,
) -> bool {
    if opened_from_encrypted_envelope {
        return true;
    }
    if path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| matches!(ext.to_ascii_lowercase().as_str(), "age" | "gpg" | "pgp"))
    {
        return true;
    }
    let has_restricted_token = |s: &str| {
        let trimmed = s.trim();
        let upper = trimmed.to_ascii_uppercase();
        trimmed.contains("読後廃棄")
            || trimmed.contains("持出禁止")
            || trimmed.contains("持ち出し禁止")
            || trimmed.contains("機密性3")
            || trimmed.contains("極秘")
            || trimmed.contains("厳秘")
            || upper.contains("TLP:RED")
            || upper.contains("TLP_RED")
            || upper.contains("RESTRICTED")
    };
    if path.file_name().and_then(|n| n.to_str()).is_some_and(has_restricted_token) {
        return true;
    }
    if let Some(lbl) = label {
        if lbl.level == ibis_formats::sensitivity::SensitivityLevel::Restricted {
            return true;
        }
        if has_restricted_token(&lbl.display_name)
            || lbl.handling_notice.as_deref().is_some_and(has_restricted_token)
            || lbl.tags.iter().any(|t| has_restricted_token(t))
        {
            return true;
        }
        if let Some(policy) = &lbl.effective_policy
            && policy.resolved_tags.iter().any(|t| {
                t.sensitivity_level == Some(ibis_formats::sensitivity::SensitivityLevel::Restricted)
                    || t.id.as_deref().is_some_and(has_restricted_token)
                    || has_restricted_token(&t.label)
            })
        {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn push_moves_to_front_without_duplicates() {
        let mut list = Vec::new();
        push(&mut list, "/a.pptx".into());
        push(&mut list, "/b.pptx".into());
        push(&mut list, "/a.pptx".into());
        assert_eq!(list, [PathBuf::from("/a.pptx"), PathBuf::from("/b.pptx")]);
    }

    #[test]
    fn push_keeps_the_most_recent() {
        let mut list = Vec::new();
        for i in 0..MAX_RECENT + 5 {
            push(&mut list, format!("/{i}.pptx").into());
        }
        assert_eq!(list.len(), MAX_RECENT);
        assert_eq!(list[0], PathBuf::from(format!("/{}.pptx", MAX_RECENT + 4)));
        assert_eq!(list[MAX_RECENT - 1], PathBuf::from("/5.pptx"));
    }

    #[test]
    fn parse_keeps_order_and_skips_blank_and_repeated_lines() {
        let list = parse("/a.pptx\n\n/b.pptx\n/a.pptx\n", None);
        assert_eq!(list, [PathBuf::from("/a.pptx"), PathBuf::from("/b.pptx")]);
    }

    #[test]
    fn ios_history_stores_local_paths_relative_to_the_container() {
        let old_container = Path::new("/data/old");
        let new_container = Path::new("/data/new");
        let external = PathBuf::from("/provider/表.xlsx");
        let relative = "Documents/opened/123_表.xlsx";
        let text = serialize(&[old_container.join(relative), external.clone()], Some(old_container));

        assert_eq!(text, "ios-container:Documents/opened/123_表.xlsx\n/provider/表.xlsx\n");
        assert_eq!(parse(&text, Some(new_container)), [new_container.join(relative), external]);
    }

    #[test]
    fn ios_history_ignores_invalid_container_relative_entries() {
        let text = "ios-container:../outside.xlsx\nios-container:/outside.xlsx\nios-container:\n";
        assert!(parse(text, Some(Path::new("/data/current"))).is_empty());
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn ios_history_recovers_a_legacy_copy_after_the_data_container_moves() {
        let tmp = tempfile::tempdir().unwrap();
        let parent = tmp.path().canonicalize().unwrap();
        let old = parent.join("AAAAAAAA-BBBB-4CCC-8DDD-EEEEEEEEEEEE");
        let current = parent.join("11111111-2222-4333-8444-555555555555");
        let relative = "Documents/opened/123_book.xlsx";
        let old_copy = old.join(relative);
        std::fs::create_dir_all(old_copy.parent().unwrap()).unwrap();
        std::fs::write(&old_copy, b"test document").unwrap();
        std::fs::rename(&old, &current).unwrap();
        let new_copy = current.join(relative);
        let missing = old.join("Documents/opened/456_book.xlsx");
        let unrecognized = parent.join("other").join(relative);
        let text = format!(
            "{}\nios-container:{relative}\n{}\n{}\n",
            old_copy.display(), missing.display(), unrecognized.display(),
        );

        let list = parse(&text, Some(&current));
        assert_eq!(list, [new_copy.clone(), missing, unrecognized]);
        assert_eq!(std::fs::read(new_copy).unwrap(), b"test document");
        assert!(serialize(&list, Some(&current)).starts_with("ios-container:Documents/opened/123_book.xlsx\n"));
    }

    #[test]
    fn confidential_and_encrypted_envelope_files_are_omitted_from_recent_history() {
        use ibis_formats::sensitivity::SensitivityLabel;

        assert!(should_omit_from_recent(Path::new("/tmp/secret.docx.age"), None, false));
        assert!(should_omit_from_recent(Path::new("/tmp/secret.pdf.gpg"), None, false));
        assert!(should_omit_from_recent(Path::new("/tmp/secret.xlsx.pgp"), None, false));
        assert!(should_omit_from_recent(Path::new("/tmp/plain.docx"), None, true));

        assert!(should_omit_from_recent(Path::new("/tmp/[TLP:RED]_brief.docx"), None, false));
        assert!(should_omit_from_recent(Path::new("/tmp/[読後廃棄]_plan.pdf"), None, false));
        assert!(should_omit_from_recent(Path::new("/tmp/持出禁止_notes.xlsx"), None, false));
        assert!(should_omit_from_recent(Path::new("/tmp/[機密性3]_budget.xlsx"), None, false));

        let restricted = SensitivityLabel::from_name("極秘");
        assert!(should_omit_from_recent(Path::new("/tmp/doc.docx"), Some(&restricted), false));

        let mut internal_with_notice = SensitivityLabel::from_name("社内限り");
        internal_with_notice.tags = vec!["読後廃棄".to_string()];
        assert!(should_omit_from_recent(Path::new("/tmp/doc.docx"), Some(&internal_with_notice), false));

        let internal = SensitivityLabel::from_name("社内限り");
        assert!(!should_omit_from_recent(Path::new("/tmp/regular_minutes.docx"), Some(&internal), false));
        assert!(!should_omit_from_recent(Path::new("/tmp/public_report.pdf"), None, false));
    }
}
