// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use percent_encoding::percent_decode_str;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum DocumentLink<'a> {
    Help(String),
    Folder(String),
    WebSample(&'a str),
    CloudVault(&'a str),
}

impl<'a> DocumentLink<'a> {
    pub(crate) fn parse(href: &'a str) -> Option<Self> {
        if href.contains(['\\', '#', '<', '>'])
            || href
                .chars()
                .any(|ch| ch.is_control() || ch.is_ascii_whitespace())
        {
            return None;
        }
        // Treat root-relative Web links and `./` links as the same app address.
        let path = href
            .strip_prefix("./")
            .or_else(|| href.strip_prefix('/'))
            .unwrap_or(href);
        if let Some(path) = path.strip_prefix("help/") {
            return Some(Self::Help(format!("help/{}", decode_path(path)?)));
        }
        if let Some(path) = path.strip_prefix("vault/") {
            return Some(Self::Folder(decode_path(path)?));
        }
        if let Some(sample) = path.strip_prefix("samples/") {
            decode_path(sample)?;
            return Some(Self::WebSample(path));
        }
        if path.starts_with("api/github/file?path=")
            || path.starts_with("api/google/drive/file?id=")
        {
            return Some(Self::CloudVault(path));
        }
        None
    }
}

pub(crate) fn web_href(url: &str) -> Option<String> {
    match DocumentLink::parse(url)? {
        DocumentLink::WebSample(path) => Some(format!("./{path}")),
        DocumentLink::CloudVault(path) => Some(format!("/{path}")),
        _ => None,
    }
}

fn decode_path(path: &str) -> Option<String> {
    if path.contains('?') {
        return None;
    }
    let mut decoded = Vec::new();
    for segment in path.split('/') {
        let name = percent_decode_str(segment).decode_utf8().ok()?;
        if name.is_empty()
            || name.starts_with('.')
            || name.contains(['/', '\\', ':'])
            || name.chars().any(char::is_control)
        {
            return None;
        }
        decoded.push(name);
    }
    Some(decoded.join("/"))
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows", test))]
pub(crate) fn folder_href(path: &str) -> String {
    use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};

    const PATH_ENCODE_SET: &AsciiSet = &NON_ALPHANUMERIC
        .remove(b'/')
        .remove(b'.')
        .remove(b'-')
        .remove(b'_')
        .remove(b'~');
    let encoded = utf8_percent_encode(path, PATH_ENCODE_SET);
    format!("./vault/{encoded}")
}

pub(crate) fn markdown_link(label: &str, href: &str) -> String {
    // File titles are text, even when a filename contains Markdown syntax.
    let mut escaped = String::new();
    for ch in label.chars().take(250) {
        if ch.is_ascii_punctuation() {
            escaped.push('\\');
        }
        escaped.push(if ch.is_control() { ' ' } else { ch });
    }
    format!("[{escaped}](<{href}>)")
}

#[cfg(test)]
mod tests {
    use super::{DocumentLink, folder_href, markdown_link};

    #[test]
    fn document_links_resolve_within_their_namespace() {
        assert_eq!(
            DocumentLink::parse("./help/samples/knowledge-note.md"),
            Some(DocumentLink::Help("help/samples/knowledge-note.md".into()))
        );
        assert_eq!(
            DocumentLink::parse("./samples/example.xlsx"),
            Some(DocumentLink::WebSample("samples/example.xlsx"))
        );
        assert_eq!(
            DocumentLink::parse("/api/github/file?path=A%2FB.md"),
            Some(DocumentLink::CloudVault("api/github/file?path=A%2FB.md"))
        );
        assert_eq!(
            DocumentLink::parse("/api/google/drive/file?id=abc&name=Doc.docx"),
            Some(DocumentLink::CloudVault(
                "api/google/drive/file?id=abc&name=Doc.docx"
            ))
        );
        let path = "共有資料/議事録 (案) [D] 100%#1.md";
        assert_eq!(
            DocumentLink::parse(&folder_href(path)),
            Some(DocumentLink::Folder(path.into()))
        );
    }

    #[test]
    fn paths_outside_document_namespaces_remain_inactive() {
        for href in [
            "//example.org/samples/file.md",
            "file:///private/report.docx",
            "javascript:alert(1)",
            "../vault/notes.md",
            "./vault/../notes.md",
            "./vault/%2e%2e/notes.md",
            "./vault/C:%5cnotes.md",
            "./vault/part%2Fnotes.md",
            "./vault/%00notes.md",
            "./vault/.git/config",
            "./vault/",
            "./samples/../api/github/file",
            "/api/github/tree",
        ] {
            assert_eq!(DocumentLink::parse(href), None, "{href}");
        }
    }

    #[test]
    fn generated_markdown_keeps_the_file_title_and_href() {
        use crate::markdown_view::{PlanBlock, make_plan};

        let label = "議事録 [案] (2026) #1.md";
        let href = folder_href(&format!("共有/{label}"));
        let plan = make_plan(&format!("- {}", markdown_link(label, &href))).unwrap();
        let PlanBlock::Para(paragraph) = &plan.blocks[0] else {
            panic!("expected a list item")
        };
        assert_eq!(paragraph.text, label);
        assert!(
            paragraph
                .spans
                .iter()
                .any(|span| span.link.as_deref() == Some(href.as_str()))
        );
    }
}
