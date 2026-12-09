// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Explicit sharing/dismissal of the previous session's `last-panic.log`.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU8, Ordering};

use gpui_kit::{App, ClipboardItem};

const GITHUB_ISSUE_URL: &str = "https://github.com/sorane-dev/docs/issues/new";
const MAX_REPORT_BYTES: usize = 16 * 1024;

// 0 = unchecked, 1 = none, 2 = available
static PENDING_CACHE: AtomicU8 = AtomicU8::new(0);

pub fn last_panic_path() -> Option<PathBuf> {
    crate::app_data::base().map(|base| base.join("ibisOffice").join("crash-logs").join("last-panic.log"))
}

pub fn has_pending_report() -> bool {
    match PENDING_CACHE.load(Ordering::Relaxed) {
        1 => false,
        2 => true,
        _ => {
            let exists = last_panic_path().is_some_and(|p| p.is_file());
            PENDING_CACHE.store(if exists { 2 } else { 1 }, Ordering::Relaxed);
            exists
        }
    }
}

fn scrub_home_segment(text: &str, needle: &str, replacement: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(pos) = rest.find(needle) {
        out.push_str(&rest[..pos]);
        out.push_str(replacement);
        let after = &rest[pos + needle.len()..];
        let seg_end = after
            .find(|c: char| {
                c.is_whitespace()
                    || matches!(c, '/' | '\\' | '"' | '\'' | ':' | ')' | ']' | '>' | ',' | ';')
            })
            .unwrap_or(after.len());
        if seg_end > 0 {
            out.push_str("<USER>");
            rest = &after[seg_end..];
        } else {
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

fn scrub_windows_users_paths(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < bytes.len() {
        if i + 9 <= bytes.len() && bytes[i].is_ascii_alphabetic() && bytes[i + 1] == b':' {
            let tail = &text[i + 2..];
            let matched = ["\\Users\\", "/Users/", "\\users\\", "/users/"]
                .iter()
                .find(|&&pfx| tail.starts_with(pfx));
            if let Some(&pfx) = matched {
                out.push_str(&text[i..i + 2]);
                out.push_str(pfx);
                let after = &tail[pfx.len()..];
                let seg_end = after
                    .find(|c: char| {
                        c.is_whitespace()
                            || matches!(c, '/' | '\\' | '"' | '\'' | ':' | ')' | ']' | '>' | ',' | ';')
                    })
                    .unwrap_or(after.len());
                if seg_end > 0 {
                    out.push_str("<USER>");
                }
                i = i + 2 + pfx.len() + seg_end;
                continue;
            }
        }
        let ch = text[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Mask Content DLP secrets/PII and scrub OS user home paths from a crash report before copying/sharing.
pub(crate) fn sanitize_crash_report(raw: &str) -> String {
    let mut text = raw.to_string();
    for env_key in ["HOME", "USERPROFILE"] {
        if let Some(val) = std::env::var_os(env_key) {
            let s = val.to_string_lossy();
            let s = s.trim_end_matches(['/', '\\']);
            if s.len() >= 4 && s != "/" {
                text = text.replace(s, "<HOME>");
            }
        }
    }
    text = scrub_home_segment(&text, "/Users/", "/Users/");
    text = scrub_home_segment(&text, "/home/", "/home/");
    text = scrub_windows_users_paths(&text);
    ibis_formats::content_dlp::mask_content_dlp(&text).masked_text
}

pub fn read_pending_report() -> Option<String> {
    let path = last_panic_path()?;
    let raw = std::fs::read_to_string(path).ok()?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let sanitized = sanitize_crash_report(trimmed);
    Some(truncate_utf8(&sanitized, MAX_REPORT_BYTES))
}

fn truncate_utf8(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}\n... (truncated)", &s[..end])
}

pub fn dismiss_report() {
    if let Some(path) = last_panic_path() {
        let _ = std::fs::remove_file(path);
    }
    PENDING_CACHE.store(1, Ordering::Relaxed);
}

pub fn share_report(cx: &mut App) -> Option<String> {
    let report = read_pending_report()?;
    cx.write_to_clipboard(ClipboardItem::new_string(report.clone()));
    #[cfg(target_os = "android")]
    {
        gpui_android::share_text("soraneDocs Crash Report", &report);
    }
    #[cfg(not(target_os = "android"))]
    {
        crate::external::open_url(GITHUB_ISSUE_URL, cx);
    }
    dismiss_report();
    Some(crate::i18n::text("crash-report.copied-issue").to_string())
}

#[cfg(test)]
mod tests {
    use super::{sanitize_crash_report, truncate_utf8};

    #[test]
    fn truncate_utf8_respects_char_boundaries() {
        let s = "あいうえお";
        let out = truncate_utf8(s, 7);
        assert!(out.starts_with("あい"));
        assert!(out.ends_with("... (truncated)"));
    }

    #[test]
    fn crash_report_scrubs_home_paths_secrets_and_pii() {
        let sample = concat!(
            "panicked opening /Users/alice/Documents/budget.xlsx and /home/bob/secret.docx\n",
            "windows: C:\\Users\\charlie\\Desktop\\memo.pdf\n",
            "user=yamada@example.go.jp tel=090-1234-5678 mynum=123456789018\n",
            "-----BEGIN PRIVATE KEY-----\nMIIBVwIBADANBgkqhkiG9w0BAQEFAASC\n-----END PRIVATE KEY-----\n"
        );
        let cleaned = sanitize_crash_report(sample);
        assert!(!cleaned.contains("alice"), "{cleaned}");
        assert!(!cleaned.contains("bob"), "{cleaned}");
        assert!(!cleaned.contains("charlie"), "{cleaned}");
        assert!(!cleaned.contains("yamada@example.go.jp"), "{cleaned}");
        assert!(!cleaned.contains("090-1234-5678"), "{cleaned}");
        assert!(!cleaned.contains("123456789018"), "{cleaned}");
        assert!(!cleaned.contains("BEGIN PRIVATE KEY"), "{cleaned}");
        assert!(cleaned.contains("/Users/<USER>/Documents/budget.xlsx"), "{cleaned}");
        assert!(cleaned.contains("/home/<USER>/secret.docx"), "{cleaned}");
        assert!(cleaned.contains("C:\\Users\\<USER>\\Desktop\\memo.pdf"), "{cleaned}");
        assert!(cleaned.contains("[REDACTED:PRIVATE_KEY]"), "{cleaned}");
    }
}
