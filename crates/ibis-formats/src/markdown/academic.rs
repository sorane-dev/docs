// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Academic & technical book authoring support (Pandoc / Quarto / BibTeX conventions):
//! - Pure-Rust BibTeX (`.bib`) parser (`@article`, `@book`, `@inproceedings`, `@misc`, etc.)
//! - Citation styles: IEEE (`[1]`), APA (`(Author, Year)`), and Japan SIST 02 (`1)`)
//! - Pandoc citation syntax: `[@key1; @key2, p. 42]`
//! - Quarto / pandoc-crossref auto-numbering & cross-references:
//!   `{#fig:id}`, `{#tbl:id}`, `{#eq:id}`, `{#sec:id}` and `@fig:id`, `@tbl:id`, `@eq:id`, `@sec:id`.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum CitationStyle {
    Ieee,
    Apa,
    Sist02,
}

impl CitationStyle {
    pub fn parse(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "apa" => Self::Apa,
            "sist02" | "sist-02" | "sist" => Self::Sist02,
            _ => Self::Ieee,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct BibEntry {
    pub entry_type: String,
    pub key: String,
    pub fields: BTreeMap<String, String>,
}

impl BibEntry {
    pub fn field(&self, name: &str) -> Option<&str> {
        self.fields.get(&name.to_ascii_lowercase()).map(String::as_str)
    }

    pub fn first_author_surname(&self) -> String {
        let Some(author) = self.field("author") else {
            return self.key.clone();
        };
        let first = author.split(" and ").next().unwrap_or(author).trim();
        if let Some((last, _)) = first.split_once(',') {
            last.trim().to_owned()
        } else {
            first
                .split_whitespace()
                .last()
                .unwrap_or(first)
                .to_owned()
        }
    }

    pub fn format_reference(&self, style: CitationStyle, index: usize) -> String {
        let author = self.field("author").unwrap_or("Unknown Author");
        let title = self.field("title").unwrap_or(&self.key);
        let year = self.field("year").unwrap_or("n.d.");
        let venue = self
            .field("journal")
            .or_else(|| self.field("booktitle"))
            .or_else(|| self.field("publisher"))
            .unwrap_or("");
        let pages = self.field("pages");
        let doi = self.field("doi");
        let url = self.field("url");

        let mut line = match style {
            CitationStyle::Ieee => {
                let mut s = format!("[{index}] {author}, \"{title}\"");
                if !venue.is_empty() {
                    s.push_str(&format!(", *{venue}*"));
                }
                if let Some(p) = pages {
                    s.push_str(&format!(", pp. {p}"));
                }
                s.push_str(&format!(", {year}."));
                s
            }
            CitationStyle::Apa => {
                let mut s = format!("{author} ({year}). {title}.");
                if !venue.is_empty() {
                    s.push_str(&format!(" *{venue}*."));
                }
                if let Some(p) = pages {
                    s.push_str(&format!(" pp. {p}."));
                }
                s
            }
            CitationStyle::Sist02 => {
                let mut s = format!("{index}) {author}. {title}.");
                if !venue.is_empty() {
                    s.push_str(&format!(" {venue}."));
                }
                s.push_str(&format!(" {year}"));
                if let Some(p) = pages {
                    s.push_str(&format!(", p. {p}"));
                }
                s.push('.');
                s
            }
        };

        if let Some(d) = doi {
            line.push_str(&format!(" https://doi.org/{d}"));
        } else if let Some(u) = url {
            line.push_str(&format!(" {u}"));
        }
        line
    }
}

/// Pure-Rust BibTeX parser supporting nested `{...}` and quoted `"..."` values.
pub fn parse_bibtex(input: &str) -> Vec<BibEntry> {
    let bytes = input.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    let mut entries = Vec::new();

    while i < len {
        // Find next '@'
        while i < len && bytes[i] != b'@' {
            i += 1;
        }
        if i >= len {
            break;
        }
        i += 1; // skip '@'

        let type_start = i;
        while i < len && bytes[i].is_ascii_alphabetic() {
            i += 1;
        }
        let entry_type = input[type_start..i].to_ascii_lowercase();
        while i < len && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= len || (bytes[i] != b'{' && bytes[i] != b'(') {
            continue;
        }
        let close_delim = if bytes[i] == b'{' { b'}' } else { b')' };
        i += 1; // skip opening delimiter

        if matches!(entry_type.as_str(), "comment" | "preamble" | "string") {
            let mut depth = 1usize;
            while i < len && depth > 0 {
                if bytes[i] == b'{' {
                    depth += 1;
                } else if bytes[i] == b'}' {
                    depth -= 1;
                }
                i += 1;
            }
            continue;
        }

        // Read citation key up to ','
        while i < len && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let key_start = i;
        while i < len && bytes[i] != b',' && bytes[i] != close_delim {
            i += 1;
        }
        let key = input[key_start..i].trim().to_owned();
        if i < len && bytes[i] == b',' {
            i += 1;
        }

        let mut fields = BTreeMap::new();
        while i < len {
            while i < len && (bytes[i].is_ascii_whitespace() || bytes[i] == b',') {
                i += 1;
            }
            if i >= len || bytes[i] == close_delim {
                if i < len {
                    i += 1;
                }
                break;
            }
            let fname_start = i;
            while i < len
                && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] == b'-')
            {
                i += 1;
            }
            let fname = input[fname_start..i].trim().to_ascii_lowercase();
            while i < len && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i >= len || bytes[i] != b'=' {
                while i < len && bytes[i] != b',' && bytes[i] != close_delim {
                    i += 1;
                }
                continue;
            }
            i += 1; // skip '='
            while i < len && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            let value = if i < len && bytes[i] == b'{' {
                i += 1;
                let vstart = i;
                let mut depth = 1usize;
                while i < len && depth > 0 {
                    if bytes[i] == b'{' {
                        depth += 1;
                    } else if bytes[i] == b'}' {
                        depth -= 1;
                    }
                    if depth > 0 {
                        i += 1;
                    }
                }
                let raw = input[vstart..i].trim();
                if i < len && bytes[i] == b'}' {
                    i += 1;
                }
                raw.replace(['{', '}'], "")
            } else if i < len && bytes[i] == b'"' {
                i += 1;
                let vstart = i;
                while i < len && bytes[i] != b'"' {
                    if bytes[i] == b'\\' && i + 1 < len {
                        i += 2;
                    } else {
                        i += 1;
                    }
                }
                let raw = input[vstart..i].trim();
                if i < len && bytes[i] == b'"' {
                    i += 1;
                }
                raw.replace(['{', '}'], "")
            } else {
                let vstart = i;
                while i < len && bytes[i] != b',' && bytes[i] != close_delim {
                    i += 1;
                }
                input[vstart..i].trim().to_owned()
            };
            if !fname.is_empty() {
                let normalized = value.split_whitespace().collect::<Vec<_>>().join(" ");
                fields.insert(fname, normalized);
            }
        }

        if !key.is_empty() {
            entries.push(BibEntry {
                entry_type,
                key,
                fields,
            });
        }
    }

    entries
}

#[derive(Debug, Clone, Serialize)]
pub struct AcademicProcessResult {
    pub markdown: String,
    pub style: CitationStyle,
    pub citations_resolved: usize,
    pub crossrefs_resolved: usize,
    pub bib_entries_loaded: usize,
    pub unresolved_citations: Vec<String>,
    pub unresolved_crossrefs: Vec<String>,
}

fn detect_japanese(text: &str) -> bool {
    text.chars()
        .any(|c| ('\u{3040}'..='\u{30ff}').contains(&c) || ('\u{4e00}'..='\u{9fff}').contains(&c))
}

fn format_crossref_label(kind: &str, num: usize, is_ja: bool) -> String {
    match (kind, is_ja) {
        ("fig", true) => format!("図 {num}"),
        ("fig", false) => format!("Figure {num}"),
        ("tbl", true) => format!("表 {num}"),
        ("tbl", false) => format!("Table {num}"),
        ("eq", true) => format!("式 ({num})"),
        ("eq", false) => format!("Eq. ({num})"),
        ("sec", true) => format!("第{num}節"),
        ("sec", false) => format!("Section {num}"),
        _ => format!("{kind} {num}"),
    }
}

/// Process Pandoc citations (`[@key1; @key2, p. 42]`), inline ```` ```bibtex ```` blocks
/// (plus optional external `.bib` content), and Quarto/pandoc-crossref anchors
/// (`{#fig:id}`, `{#tbl:id}`, `{#eq:id}`, `{#sec:id}` + `@fig:id` references).
pub fn process_academic_markdown(
    markdown: &str,
    external_bibtex: Option<&str>,
    style_override: Option<CitationStyle>,
) -> AcademicProcessResult {
    let is_ja = detect_japanese(markdown);
    let mut style = style_override.unwrap_or(CitationStyle::Ieee);

    // Check frontmatter for citation_style
    if style_override.is_none() {
        let trimmed = markdown.trim_start_matches('\u{feff}').trim_start();
        if let Some((fm, _)) = super::roundtrip::frontmatter(trimmed) {
            for line in fm.lines() {
                if let Some(rest) = line.trim().strip_prefix("citation_style:") {
                    style = CitationStyle::parse(rest.trim().trim_matches('"').trim_matches('\''));
                }
            }
        }
    }

    // 1. Collect BibTeX entries from external .bib and inline ```bibtex blocks (strip inline bibtex blocks from output)
    let mut bib_map: BTreeMap<String, BibEntry> = BTreeMap::new();
    if let Some(ext) = external_bibtex {
        for e in parse_bibtex(ext) {
            bib_map.insert(e.key.clone(), e);
        }
    }

    let mut stripped_lines: Vec<String> = Vec::new();
    let mut in_bib_fence = false;
    let mut bib_buf = String::new();
    let mut in_other_fence = false;

    for line in markdown.lines() {
        let t = line.trim();
        if !in_bib_fence && !in_other_fence && (t.starts_with("```bibtex") || t.starts_with("```bib")) {
            in_bib_fence = true;
            bib_buf.clear();
            continue;
        }
        if in_bib_fence {
            if t.starts_with("```") {
                for e in parse_bibtex(&bib_buf) {
                    bib_map.insert(e.key.clone(), e);
                }
                in_bib_fence = false;
                bib_buf.clear();
            } else {
                bib_buf.push_str(line);
                bib_buf.push('\n');
            }
            continue;
        }
        if t.starts_with("```") {
            in_other_fence = !in_other_fence;
        }
        stripped_lines.push(line.to_owned());
    }

    let bib_entries_loaded = bib_map.len();

    // 2. First pass: discover cross-reference anchor definitions {#fig:id}, {#tbl:id}, {#eq:id}, {#sec:id}
    let mut counters: BTreeMap<&'static str, usize> = BTreeMap::new();
    let mut anchor_labels: BTreeMap<String, String> = BTreeMap::new();
    let mut in_fence = false;

    let mut numbered_lines: Vec<String> = Vec::with_capacity(stripped_lines.len());
    for line in &stripped_lines {
        let t = line.trim();
        if t.starts_with("```") {
            in_fence = !in_fence;
            numbered_lines.push(line.clone());
            continue;
        }
        if in_fence {
            numbered_lines.push(line.clone());
            continue;
        }
        let mut updated = line.clone();
        for prefix in ["fig", "tbl", "eq", "sec"] {
            let needle = format!("{{#{prefix}:");
            while let Some(pos) = updated.find(&needle) {
                let after = &updated[pos + needle.len()..];
                if let Some(end) = after.find('}') {
                    let id = after[..end].trim().to_owned();
                    let full_key = format!("{prefix}:{id}");
                    let label = if let Some(existing) = anchor_labels.get(&full_key) {
                        existing.clone()
                    } else {
                        let c = counters.entry(prefix).or_insert(0);
                        *c += 1;
                        let lbl = format_crossref_label(prefix, *c, is_ja);
                        anchor_labels.insert(full_key.clone(), lbl.clone());
                        lbl
                    };
                    let token = &updated[pos..pos + needle.len() + end + 1];
                    let replacement = if prefix == "sec" {
                        String::new()
                    } else {
                        format!("**{label}**: ")
                    };
                    if prefix == "sec" {
                        updated = updated.replacen(token, "", 1).trim_end().to_owned();
                    } else {
                        // Remove trailing {#fig:id} and prepend **Figure 1**:
                        let cleaned = updated.replacen(token, "", 1).trim_end().to_owned();
                        updated = format!("{replacement}{cleaned}");
                    }
                } else {
                    break;
                }
            }
        }
        numbered_lines.push(updated);
    }

    // 3. Second pass: resolve @fig:id / @tbl:id / @eq:id / @sec:id and Pandoc citations [@key1; @key2, p. 42]
    let mut cited_order: Vec<String> = Vec::new();
    let mut cited_index: BTreeMap<String, usize> = BTreeMap::new();
    let mut unresolved_citations_set: BTreeSet<String> = BTreeSet::new();
    let mut unresolved_crossrefs_set: BTreeSet<String> = BTreeSet::new();
    let mut citations_resolved = 0usize;
    let mut crossrefs_resolved = 0usize;

    let mut out_lines: Vec<String> = Vec::with_capacity(numbered_lines.len());
    in_fence = false;

    for line in &numbered_lines {
        let t = line.trim();
        if t.starts_with("```") {
            in_fence = !in_fence;
            out_lines.push(line.clone());
            continue;
        }
        if in_fence {
            out_lines.push(line.clone());
            continue;
        }

        // 3a. Resolve bracketed Pandoc citations: [@key1; @key2, p. 42]
        // Only run when BibTeX entries or an explicit bibliography were provided so unrelated `[@...]` brackets are untouched.
        let s = if bib_entries_loaded > 0 || external_bibtex.is_some() {
            let mut buf = String::with_capacity(line.len() + 16);
            let bytes = line.as_bytes();
            let mut i = 0;
            while i < bytes.len() {
                if bytes[i] == b'[' && bytes.get(i + 1) == Some(&b'@') {
                    if let Some(rel_end) = line[i + 1..].find(']') {
                        let inner = &line[i + 1..i + 1 + rel_end];
                        let parts: Vec<&str> = inner.split(';').collect();
                        let mut rendered_items = Vec::new();
                        for part in parts {
                            let pt = part.trim();
                            if let Some(after_at) = pt.strip_prefix('@') {
                                let (key_raw, locator) = match after_at.find([',', ' ']) {
                                    Some(sep) => (&after_at[..sep], after_at[sep..].trim()),
                                    None => (after_at, ""),
                                };
                                let key = key_raw.trim();
                                if let Some(entry) = bib_map.get(key) {
                                    citations_resolved += 1;
                                    let idx = *cited_index.entry(key.to_owned()).or_insert_with(|| {
                                        cited_order.push(key.to_owned());
                                        cited_order.len()
                                    });
                                    let item = match style {
                                        CitationStyle::Ieee => {
                                            if locator.is_empty() {
                                                format!("{idx}")
                                            } else {
                                                format!("{idx}{locator}")
                                            }
                                        }
                                        CitationStyle::Apa => {
                                            let yr = entry.field("year").unwrap_or("n.d.");
                                            let sur = entry.first_author_surname();
                                            if locator.is_empty() {
                                                format!("{sur}, {yr}")
                                            } else {
                                                format!("{sur}, {yr}{locator}")
                                            }
                                        }
                                        CitationStyle::Sist02 => {
                                            if locator.is_empty() {
                                                format!("{idx})")
                                            } else {
                                                format!("{idx}){locator}")
                                            }
                                        }
                                    };
                                    rendered_items.push(item);
                                } else {
                                    unresolved_citations_set.insert(key.to_owned());
                                    rendered_items.push(format!("?{key}"));
                                }
                            }
                        }
                        let joined = match style {
                            CitationStyle::Ieee => format!("[{}]", rendered_items.join(", ")),
                            CitationStyle::Apa => format!("({})", rendered_items.join("; ")),
                            CitationStyle::Sist02 => rendered_items.join(", "),
                        };
                        buf.push_str(&joined);
                        i = i + 1 + rel_end + 1;
                        continue;
                    }
                }
                let ch = line[i..].chars().next().unwrap();
                buf.push(ch);
                i += ch.len_utf8();
            }
            buf
        } else {
            line.clone()
        };

        // 3b. Resolve Quarto cross-references: @fig:id, @tbl:id, @eq:id, @sec:id
        let mut resolved = String::with_capacity(s.len() + 16);
        let sbytes = s.as_bytes();
        let mut j = 0;
        while j < sbytes.len() {
            if sbytes[j] == b'@'
                && (j == 0 || !sbytes[j - 1].is_ascii_alphanumeric())
            {
                let rest = &s[j + 1..];
                let matched_prefix = ["fig:", "tbl:", "eq:", "sec:"]
                    .iter()
                    .find(|&&p| rest.starts_with(p));
                if let Some(&prefix) = matched_prefix {
                    let after_prefix = &rest[prefix.len()..];
                    let id_len = after_prefix
                        .bytes()
                        .take_while(|b| b.is_ascii_alphanumeric() || *b == b'-' || *b == b'_')
                        .count();
                    if id_len > 0 {
                        let full_key = format!("{prefix}{}", &after_prefix[..id_len]);
                        if let Some(lbl) = anchor_labels.get(&full_key) {
                            crossrefs_resolved += 1;
                            resolved.push_str(lbl);
                        } else {
                            unresolved_crossrefs_set.insert(full_key.clone());
                            resolved.push_str(&format!("@{full_key}"));
                        }
                        j += 1 + prefix.len() + id_len;
                        continue;
                    }
                }
            }
            let ch = s[j..].chars().next().unwrap();
            resolved.push(ch);
            j += ch.len_utf8();
        }

        out_lines.push(resolved);
    }

    // 4. Append auto-generated bibliography section if citations were resolved
    if !cited_order.is_empty() {
        out_lines.push(String::new());
        out_lines.push(if is_ja {
            "## 参考文献".to_owned()
        } else {
            "## References".to_owned()
        });
        out_lines.push(String::new());
        for (idx, key) in cited_order.iter().enumerate() {
            if let Some(entry) = bib_map.get(key) {
                out_lines.push(format!("- {}", entry.format_reference(style, idx + 1)));
            }
        }
    }

    AcademicProcessResult {
        markdown: out_lines.join("\n") + "\n",
        style,
        citations_resolved,
        crossrefs_resolved,
        bib_entries_loaded,
        unresolved_citations: unresolved_citations_set.into_iter().collect(),
        unresolved_crossrefs: unresolved_crossrefs_set.into_iter().collect(),
    }
}
