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
    // K0182: decided in one place (`app_data::recent_files_path`).
    crate::app_data::recent_files_path()
}

/// The stored list; empty if there is none or it cannot be read.
pub fn load() -> Vec<PathBuf> {
    load_entries().into_iter().map(|entry| entry.path).collect()
}

/// An item of the list: the path the app shows and opens, and the reference to the original file where the system hands a file over by something other than a path (K0170: an Android
/// content URI whose permission the app keeps, an iOS security-scoped bookmark, base64 of its data). With a reference, the file is edited and saved **in the original place**, never in
/// a copy the app made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub path: PathBuf,
    pub reference: Option<String>,
}

/// The stored items, most recent first (a line is `path`, or `path<TAB>reference`: a list written before references are read as it is).
pub fn load_entries() -> Vec<Entry> {
    let Some(store) = store_path() else { return Vec::new() };
    let Ok(text) = std::fs::read_to_string(store) else { return Vec::new() };
    // (A list stored with the extended-length form of Windows paths is read in the plain one.)
    parse_entries(&text).into_iter().map(|e| Entry { path: crate::plain_path::plain(&e.path), reference: e.reference }).collect()
}

/// The reference of the item for `path`, if it has one.
pub fn reference_of(path: &Path) -> Option<String> {
    load_entries().into_iter().find(|entry| entry.path == path).and_then(|entry| entry.reference)
}

/// What opening the item means for saving (K0170 P12): a reference means the original place; otherwise the path itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SaveTarget {
    Path(PathBuf),
    Reference(String),
}

/// Where the document opened from `entry` is saved: the reference when it has one (the original file), else its path. Never a path of a copy the app made for a reference.
pub fn save_target(entry: &Entry) -> SaveTarget {
    match &entry.reference {
        Some(reference) => SaveTarget::Reference(reference.clone()),
        None => SaveTarget::Path(entry.path.clone()),
    }
}

/// Put `path` first with the `reference` the system gave for the original file (the list keeps one reference per path; a later `add` of the same path keeps it).
pub fn add_with_reference(path: &Path, reference: &str) -> Vec<PathBuf> {
    let mut entries = load_entries();
    let path = crate::plain_path::canonical(path).unwrap_or_else(|_| path.to_path_buf());
    push_entry(&mut entries, Entry { path, reference: (!reference.is_empty() && !reference.contains(['\n', '\r', '\t'])).then(|| reference.to_string()) });
    save_entries(&entries);
    entries.into_iter().map(|e| e.path).collect()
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
    let mut entries = load_entries();
    // The absolute path, so the same file opened from different working
    // directories is one entry.
    let path = crate::plain_path::canonical(path).unwrap_or_else(|_| path.to_path_buf());
    // The reference an earlier open of this path left stays with it.
    let reference = entries.iter().find(|e| e.path == path).and_then(|e| e.reference.clone());
    push_entry(&mut entries, Entry { path, reference });
    save_entries(&entries);
    entries.into_iter().map(|e| e.path).collect()
}

/// Remove only the history entry; never delete the user's file.
pub(crate) fn remove(path: &Path) -> Vec<PathBuf> {
    let mut entries = load_entries();
    entries.retain(|entry| entry.path != path);
    save_entries(&entries);
    entries.into_iter().map(|e| e.path).collect()
}

/// Remove every entry from recent-files history without deleting any files on disk.
pub fn clear() -> Vec<PathBuf> {
    save_entries(&[]);
    Vec::new()
}

fn save_entries(list: &[Entry]) {
    // A failure is not dropped silently (K0170 Q5): where the data folder is not known (a phone with no `HOME`) or the file cannot be written, the log says so.
    if let Err(err) = write_entries(store_path().as_deref(), list) {
        log::warn!("recent files not saved: {err}");
    }
}

/// Write the items to `store` (the reason in words when there is no place to write it or it cannot be written): one line each, `path` or `path<TAB>reference`.
fn write_entries(store: Option<&Path>, list: &[Entry]) -> Result<(), String> {
    let Some(store) = store else { return Err("the data folder of the app is not known".into()) };
    let mut text = String::new();
    for entry in list {
        text.push_str(&entry.path.to_string_lossy());
        if let Some(reference) = &entry.reference {
            text.push('\t');
            text.push_str(reference);
        }
        text.push('\n');
    }
    let result = match store.parent() {
        Some(dir) => std::fs::create_dir_all(dir).and_then(|()| std::fs::write(store, text)),
        None => std::fs::write(store, text),
    };
    result.map_err(|err| format!("{}: {err}", store.display()))
}

fn parse_entries(text: &str) -> Vec<Entry> {
    let mut list = Vec::new();
    for line in text.lines().rev() {
        if !line.trim().is_empty() {
            let (path, reference) = match line.split_once('\t') {
                Some((path, reference)) => (path, Some(reference.to_string()).filter(|r| !r.is_empty())),
                None => (line, None),
            };
            push_entry(&mut list, Entry { path: PathBuf::from(path), reference });
        }
    }
    list
}

/// Move or insert the item at the front, keeping at most [`MAX_RECENT`] (a path with a line break or a tab cannot be stored in a line).
fn push_entry(list: &mut Vec<Entry>, entry: Entry) {
    if entry.path.to_string_lossy().contains(['\n', '\r', '\t']) {
        return;
    }
    list.retain(|e| e.path != entry.path);
    list.insert(0, entry);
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

    fn entry(path: &str) -> Entry {
        Entry { path: path.into(), reference: None }
    }

    fn paths(list: &[Entry]) -> Vec<PathBuf> {
        list.iter().map(|e| e.path.clone()).collect()
    }

    /// K0170 KR3 (Q5): no data folder is an error that `save` logs, not a silent return; a folder that can be made is written.
    #[test]
    fn kr3_a_missing_store_is_an_error_that_is_logged_not_dropped() {
        assert!(write_entries(None, &[entry("/a.docx")]).is_err());
        let dir = std::env::temp_dir().join(format!("ibis-k0170-kr3-{}", std::process::id())); // temp-ok: the unit test's own folder
        let store = dir.join("deep").join("recent-files.txt");
        write_entries(Some(&store), &[entry("/a.docx"), entry("/b.docx")]).unwrap();
        assert_eq!(paths(&parse_entries(&std::fs::read_to_string(&store).unwrap())), [PathBuf::from("/a.docx"), PathBuf::from("/b.docx")]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// K0170 KM2 (the part that does not move the storage): a path that does not exist, or cannot be made absolute, is kept as it is (the list shows it greyed and the click says why).
    #[test]
    fn km2_a_path_that_cannot_be_made_absolute_is_kept_as_given() {
        let mut list = Vec::new();
        push_entry(&mut list, entry("/does/not/exist-k0170.docx"));
        assert_eq!(paths(&list), [PathBuf::from("/does/not/exist-k0170.docx")]);
        assert!(crate::plain_path::canonical(Path::new("/does/not/exist-k0170.docx")).is_err());
    }

    #[test]
    fn push_moves_to_front_without_duplicates() {
        let mut list = Vec::new();
        push_entry(&mut list, entry("/a.pptx"));
        push_entry(&mut list, entry("/b.pptx"));
        push_entry(&mut list, entry("/a.pptx"));
        assert_eq!(paths(&list), [PathBuf::from("/a.pptx"), PathBuf::from("/b.pptx")]);
    }

    #[test]
    fn push_keeps_the_most_recent() {
        let mut list = Vec::new();
        for i in 0..MAX_RECENT + 5 {
            push_entry(&mut list, entry(&format!("/{i}.pptx")));
        }
        assert_eq!(list.len(), MAX_RECENT);
        assert_eq!(list[0].path, PathBuf::from(format!("/{}.pptx", MAX_RECENT + 4)));
        assert_eq!(list[MAX_RECENT - 1].path, PathBuf::from("/5.pptx"));
    }

    #[test]
    fn parse_keeps_order_and_skips_blank_and_repeated_lines() {
        let list = parse_entries("/a.pptx\n\n/b.pptx\n/a.pptx\n");
        assert_eq!(paths(&list), [PathBuf::from("/a.pptx"), PathBuf::from("/b.pptx")]);
    }

    /// K0170 P08: an item keeps its reference in the line (`path<TAB>reference`); a line with a path only is read as before; a reference is not lost when the path is added again.
    #[test]
    fn p08_the_line_holds_the_reference_and_old_lines_are_read() {
        let text = "/c.pptx\tYm9va21hcms=\n/b.xlsx\tcontent://docs/doc%3A2\n/old.docx\n";
        let entries = parse_entries(text);
        assert_eq!(entries[0], Entry { path: "/c.pptx".into(), reference: Some("Ym9va21hcms=".into()) });
        assert_eq!(entries[1], Entry { path: "/b.xlsx".into(), reference: Some("content://docs/doc%3A2".into()) });
        assert_eq!(entries[2], Entry { path: "/old.docx".into(), reference: None });
        let dir = std::env::temp_dir().join(format!("ibis-k0170-p08-{}", std::process::id())); // temp-ok: the unit test's own folder
        let store = dir.join("recent-files.txt");
        write_entries(Some(&store), &entries).unwrap();
        assert_eq!(parse_entries(&std::fs::read_to_string(&store).unwrap()), entries);
        let _ = std::fs::remove_dir_all(&dir);
        // A path with a tab cannot be stored (it would be read as a reference).
        let mut list = Vec::new();
        push_entry(&mut list, Entry { path: "/a\tb.docx".into(), reference: None });
        assert!(list.is_empty());
    }

    /// K0170 P12: opening an item saves to its original reference, never to the path of a copy the app holds; an item with no reference saves to its path.
    #[test]
    fn p12_an_item_with_a_reference_saves_to_the_original() {
        let with = Entry { path: "/data/user/0/app/files/opened/1/a.docx".into(), reference: Some("content://docs/doc%3A9".into()) };
        assert_eq!(save_target(&with), SaveTarget::Reference("content://docs/doc%3A9".into()));
        let without = Entry { path: "/Users/a/a.docx".into(), reference: None };
        assert_eq!(save_target(&without), SaveTarget::Path("/Users/a/a.docx".into()));
    }

    fn app_source(file: &str) -> String {
        std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").join(file)).unwrap_or_else(|e| panic!("{file}: {e}"))
    }

    /// K0170 P08/P09 (the part the source shows): each phone app keeps the original of a file it opened across restarts: Android its content URI with a lasting permission, iOS a bookmark.
    /// The save goes to the original resolved from that record when the in-memory map is empty (a restarted app).
    #[test]
    fn p08_p09_the_originals_are_kept_across_restarts() {
        let java = app_source("apps/android/src/jp/ne/ibis/ibisOffice/IbisActivity.java");
        assert!(java.contains("takePersistableUriPermission") && java.contains("getSharedPreferences(ORIGINALS_PREFS") && java.contains("Uri uri = originalOf(localPath);"));
        let ios = app_source("apps/ios/main.m");
        assert!(ios.contains("bookmarkDataWithOptions") && ios.contains("URLByResolvingBookmarkData") && ios.contains("NSURL *url = IbisOriginalOf(localPath);"));
    }

    /// K0170 P07 (the user's decision: the original file is edited directly): the working copy is a temporary file while the document is open, not a substitute for the original. Each open makes
    /// it again from the original (the recent list too: the old copy is never opened), a copy that cannot be made says why, and the copy is deleted when the document is closed.
    #[test]
    fn p07_the_copy_is_temporary_and_made_from_the_original_at_each_open() {
        let java = app_source("apps/android/src/jp/ne/ibis/ibisOffice/IbisActivity.java");
        assert!(java.contains("public String refreshFromOriginal") && java.contains("public void releaseWorkingCopy") && java.contains("getContentResolver().openInputStream(uri)"));
        let ios = app_source("apps/ios/main.m");
        assert!(ios.contains("int ibis_ios_refresh_from_original") && ios.contains("void ibis_ios_release_working_copy") && ios.contains("dataWithContentsOfURL:url"));
        // Every open from the user's side (the recent list included) goes through the refresh, before the document is opened and not at all when it cannot be read.
        let guard = app_source("crates/ibis-office-shell/src/open_guard.rs");
        let refresh = guard.find("working_copy::refresh_from_original(&path)").expect("open_path_or_raise refreshes the copy");
        assert!(refresh < guard.find("self.open_path(path, None, window, cx)").unwrap());
        assert!(guard.contains("shell.open-original-unreadable"));
        // The copy goes when the document is closed.
        assert!(app_source("crates/ibis-office-shell/src/editor.rs").contains("crate::working_copy::release(&path)"));
        // The copy path is named by the original (a hash), so opening the file again is the same recent item; a window closed by its own button releases the copy too.
        assert!(java.contains("originalHash(uri)") && ios.contains("CC_SHA1") && ios.contains("static NSString *IbisKey"));
        assert!(app_source("crates/ibis-office-shell/src/editor.rs").contains("goes with the window"));
        // At the start of the app the working copies of an earlier run are deleted (once per process, so a re-created screen with a document open keeps its copy); the originals stay.
        assert!(java.contains("private static String key(String path)") && java.contains("getCanonicalPath()") && java.contains("sweepWorkingCopies();") && java.contains("workingCopiesSwept") && java.contains("deleteTree(new File(getFilesDir(), \"opened\"))"));
        assert!(ios.contains("removeItemAtPath:[docs stringByAppendingPathComponent:@\"opened\"]"));
        assert!(ios.find("removeItemAtPath:[docs stringByAppendingPathComponent:@\"opened\"]").unwrap() < ios.find("[[IbisViewController alloc] init]").unwrap());
        // The reason is a sentence of the user's language, in every language.
        for lang in ["en", "ja", "de", "fr", "es", "it", "pt", "nl", "ru", "ko", "zh-Hans", "zh-Hant", "ar", "he", "hi", "id", "th", "tr", "vi"] {
            let tsv = app_source(&format!("crates/ibis-office-base/i18n/{lang}/shell.tsv"));
            assert!(tsv.lines().any(|l| l.starts_with("shell.open-original-unreadable\t")), "{lang}");
        }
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
