// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Shared pure-Rust / WASM-compatible Vault indexing core.
//!
//! Unifies Markdown tag/alias/link extraction, reference and Wiki-link
//! resolution, backlink/outgoing graph construction, line search, query
//! matching, and lightweight Vault ontology assembly across Desktop
//! (`ibis-office-shell::folder_context`), Web (`sorane-workspace::web_platform`),
//! and in-memory demo indexing (`base_view::index_in_memory_vault_files`).

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

use pulldown_cmark::{Event, LinkType, Options, Parser, Tag, TagEnd};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::base_view::{
    BaseObjectKind, BaseViewSpec, FileMetaSidecar, OntologyActionSpec, PropertyCrosswalk,
    PropertySourceLayer, PropertyValue, VaultObjectRecord, extract_csv_lightweight_meta,
    extract_markdown_frontmatter_props, extract_ooxml_lightweight_meta,
    extract_pdf_lightweight_meta, parse_base_view_markdown, parse_file_meta_sidecar,
    parse_obsidian_base_yaml, parse_ontology_action_markdown, parse_property_crosswalk,
};
use crate::binding_ir::VaultExtractedSource;
use crate::form_assist::VaultCredentialSummary;

/// Line-level content hit from searching Vault files.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContentSearchHit {
    pub path: String,
    pub line: usize,
    pub excerpt: String,
}

/// Public snapshot of a Markdown backlink inside an open Vault folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VaultBacklink {
    pub path: String,
    pub line: usize,
    pub excerpt: String,
}

/// Extracted Markdown/Wiki link prior to target resolution against a Vault file list.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RawLink {
    pub target_raw: String,
    pub is_wiki: bool,
    pub heading: Option<String>,
    pub line: usize,
    pub excerpt: String,
}

/// Resolved backlink including the heading anchor inside the source note.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RichBacklink {
    pub source_path: String,
    pub heading: Option<String>,
    pub line: usize,
    pub excerpt: String,
}

/// Pure file-level ontology metadata extracted from one Vault file (cached by Desktop
/// in Turso SQLite via `#[serde(flatten)]` and computed directly in memory on Web).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct VaultObjectMeta {
    pub doc_type: Option<String>,
    pub title: Option<String>,
    pub tags: Vec<String>,
    pub properties: BTreeMap<String, PropertyValue>,
    pub base_view: Option<BaseViewSpec>,
    pub sidecar: Option<FileMetaSidecar>,
    pub crosswalk: Option<PropertyCrosswalk>,
    #[serde(default)]
    pub ontology_action: Option<OntologyActionSpec>,
}

/// Input entry for [`assemble_vault_ontology`].
#[derive(Clone, Copy, Debug)]
pub struct VaultObjectInput<'a> {
    pub relative: &'a str,
    pub size_bytes: u64,
    pub modified_epoch: u64,
    pub meta: &'a VaultObjectMeta,
}

/// Assembled Vault ontology tables/records produced by [`assemble_vault_ontology`].
#[derive(Clone, Debug, Default)]
pub struct VaultOntologySnapshot {
    pub objects: Vec<VaultObjectRecord>,
    pub views: Vec<BaseViewSpec>,
    pub crosswalk: Option<PropertyCrosswalk>,
    pub actions: Vec<OntologyActionSpec>,
}

/// Truncate `line` to at most `limit` Unicode scalar values, appending `…` when cut.
pub fn excerpt(line: &str, limit: usize) -> String {
    match line.char_indices().nth(limit) {
        Some((end, _)) => format!("{}…", &line[..end]),
        None => line.into(),
    }
}

/// Normalize a Markdown/YAML tag (`#Topic/Sub/` -> `topic/sub`).
pub fn normalize_tag(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_start_matches('#').trim_matches('/');
    if trimmed.is_empty() {
        return None;
    }
    Some(trimmed.to_lowercase())
}

fn push_yaml_tags(value: Option<&Value>, out: &mut BTreeSet<String>) {
    match value {
        Some(Value::String(tag)) => {
            if let Some(normalized) = normalize_tag(tag) {
                out.insert(normalized);
            }
        }
        Some(Value::Array(items)) => {
            for item in items {
                if let Some(tag) = item.as_str().and_then(normalize_tag) {
                    out.insert(tag);
                }
            }
        }
        _ => {}
    }
}

fn push_yaml_aliases(value: Option<&Value>, out: &mut BTreeSet<String>) {
    match value {
        Some(Value::String(alias)) => {
            let trimmed = alias.trim();
            if !trimmed.is_empty() {
                out.insert(trimmed.to_lowercase());
            }
        }
        Some(Value::Array(items)) => {
            for item in items {
                if let Some(alias) = item.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                    out.insert(alias.to_lowercase());
                }
            }
        }
        _ => {}
    }
}

/// Extract Obsidian/Markdown `#inline-tags` from plain paragraph/list/heading text.
pub fn extract_inline_tags(text: &str, out: &mut BTreeSet<String>) {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let mut i = 0;
    while i < chars.len() {
        let (byte_idx, ch) = chars[i];
        if ch == '#' {
            let valid_before = i == 0 || {
                let prev = chars[i - 1].1;
                !prev.is_alphanumeric() && !matches!(prev, '_' | '-' | '/' | '#')
            };
            if valid_before {
                let start = byte_idx + 1;
                let mut j = i + 1;
                while j < chars.len() {
                    let c = chars[j].1;
                    if c.is_alphanumeric() || matches!(c, '_' | '-' | '/') {
                        j += 1;
                    } else {
                        break;
                    }
                }
                let end = chars.get(j).map_or(text.len(), |(idx, _)| *idx);
                let raw = text[start..end].trim_matches('/');
                if !raw.is_empty() && !raw.chars().all(|c| c.is_ascii_digit()) {
                    out.insert(raw.to_lowercase());
                }
                i = j;
                continue;
            }
        }
        i += 1;
    }
}

/// Extract sorted normalized tags, aliases, and [`RawLink`]s from Markdown content.
///
/// Honors YAML frontmatter (`tags`/`tag`/`aliases`/`alias`), suppresses tags on reserved
/// OKF index/log files carrying a `type`, excludes code blocks, images, and link labels
/// from inline `#tag` detection, and records 1-based line numbers + active headings.
pub fn extract_markdown_metadata(relative: &str, content: &str) -> (Vec<String>, Vec<String>, Vec<RawLink>) {
    let mut tags = BTreeSet::new();
    let mut aliases = BTreeSet::new();
    let mut skip_reserved_okf_tags = false;

    if let Ok(Some(frontmatter)) = crate::okf::frontmatter_map(content) {
        let is_reserved_name = matches!(relative.rsplit('/').next(), Some("index.md" | "log.md"));
        let has_okf_type = frontmatter
            .get("type")
            .and_then(Value::as_str)
            .is_some_and(|v| !v.trim().is_empty());
        skip_reserved_okf_tags = is_reserved_name && has_okf_type;
        if !skip_reserved_okf_tags {
            push_yaml_tags(frontmatter.get("tags"), &mut tags);
            push_yaml_tags(frontmatter.get("tag"), &mut tags);
        }
        push_yaml_aliases(frontmatter.get("aliases"), &mut aliases);
        push_yaml_aliases(frontmatter.get("alias"), &mut aliases);
    }

    let options = Options::ENABLE_WIKILINKS | Options::ENABLE_TABLES | Options::ENABLE_FOOTNOTES;
    let body = crate::markdown::body_without_frontmatter(content);
    let body_offset = content.len() - body.len();
    let newlines: Vec<_> = content
        .match_indices('\n')
        .map(|(offset, _)| offset)
        .collect();
    let mut heading = None;
    let mut pending_heading = None::<String>;
    let mut image_depth = 0usize;
    let mut link_depth = 0usize;
    let mut code_block_depth = 0usize;
    let mut links = Vec::new();

    for (event, range) in Parser::new_ext(body, options).into_offset_iter() {
        match event {
            Event::Start(Tag::Heading { .. }) => pending_heading = Some(String::new()),
            Event::End(TagEnd::Heading(_)) => {
                heading = pending_heading
                    .take()
                    .filter(|text| !text.trim().is_empty());
            }
            Event::Start(Tag::CodeBlock(_)) => code_block_depth += 1,
            Event::End(TagEnd::CodeBlock) => code_block_depth = code_block_depth.saturating_sub(1),
            Event::Text(text) => {
                if let Some(heading) = pending_heading.as_mut() {
                    heading.push_str(&text);
                }
                if !skip_reserved_okf_tags
                    && image_depth == 0
                    && link_depth == 0
                    && code_block_depth == 0
                {
                    extract_inline_tags(&text, &mut tags);
                }
            }
            Event::Code(text) => {
                if let Some(heading) = pending_heading.as_mut() {
                    heading.push_str(&text);
                }
            }
            Event::Start(Tag::Image { .. }) => image_depth += 1,
            Event::End(TagEnd::Image) => image_depth = image_depth.saturating_sub(1),
            Event::Start(Tag::Link {
                link_type,
                dest_url,
                ..
            }) => {
                link_depth += 1;
                if image_depth > 0 {
                    continue;
                }
                let is_wiki = match link_type {
                    LinkType::WikiLink { .. } => true,
                    LinkType::Autolink | LinkType::Email => continue,
                    _ => false,
                };
                let line = newlines.partition_point(|offset| *offset < body_offset + range.start);
                let start = line.checked_sub(1).map_or(0, |index| newlines[index] + 1);
                let end = newlines.get(line).copied().unwrap_or(content.len());
                links.push(RawLink {
                    target_raw: dest_url.into_string(),
                    is_wiki,
                    heading: heading.clone(),
                    line: line + 1,
                    excerpt: excerpt(content[start..end].trim(), 120),
                });
            }
            Event::End(TagEnd::Link) => link_depth = link_depth.saturating_sub(1),
            _ => {}
        }
    }

    (
        tags.into_iter().collect(),
        aliases.into_iter().collect(),
        links,
    )
}

fn pick_obsidian_candidate<'a>(from: &str, candidates: &[&'a String]) -> Option<&'a String> {
    let from_dir = from.rsplit_once('/').map_or("", |(dir, _)| dir);
    let from_parts: Vec<&str> = from_dir.split('/').filter(|part| !part.is_empty()).collect();
    let score = |candidate: &str| {
        let cand_dir = candidate.rsplit_once('/').map_or("", |(dir, _)| dir);
        let same_dir = cand_dir == from_dir;
        let cand_parts = cand_dir.split('/').filter(|part| !part.is_empty());
        let common = from_parts
            .iter()
            .zip(cand_parts)
            .take_while(|(a, b)| **a == *b)
            .count();
        let depth = candidate.matches('/').count();
        (same_dir, common, Reverse(depth))
    };
    let mut best: Option<(&'a String, (bool, usize, Reverse<usize>))> = None;
    let mut tied = false;
    for &candidate in candidates {
        let current = score(candidate);
        match best {
            None => best = Some((candidate, current)),
            Some((_, best_score)) if current > best_score => {
                best = Some((candidate, current));
                tied = false;
            }
            Some((_, best_score)) if current == best_score => {
                tied = true;
            }
            _ => {}
        }
    }
    (!tied).then(|| best.map(|(candidate, _)| candidate)).flatten()
}

/// Resolve an OKF URI reference or Obsidian `[[WikiLink]]` inside `files` (sorted `/`-relative paths).
///
/// Mirrors Desktop `Folder::indexed_reference_path_with_aliases`:
/// - `[[name]]` / `[[dir/name|alias#heading]]` checks exact `.md`-stripped path, case-insensitive path,
///   basename match, frontmatter `aliases`, `complete` folder guard, and Obsidian shortest-path tiebreak.
/// - Non-wiki links delegate to [`crate::okf::resolve`].
pub fn resolve_reference_path(
    files: &[String],
    complete: bool,
    is_obsidian_vault: bool,
    from: &str,
    reference: &str,
    aliases: Option<&BTreeMap<String, Vec<String>>>,
) -> Result<String, String> {
    if let Some(wiki) = reference
        .strip_prefix("[[")
        .and_then(|text| text.strip_suffix("]]"))
    {
        let target = wiki.split(['|', '#']).next().unwrap_or("").trim();
        if target.is_empty() {
            return Ok(from.to_owned());
        }
        let matches_path = |path: &str| path == target || path.strip_suffix(".md") == Some(target);
        let target_lower = target.to_lowercase();
        let matches_path_ci = |path: &str| {
            let lower = path.to_lowercase();
            lower == target_lower || lower.strip_suffix(".md") == Some(target_lower.as_str())
        };
        if target.contains('/') {
            if let Some(exact) = files.iter().find(|path| matches_path(path)) {
                return Ok(exact.clone());
            }
            let ci: Vec<&String> = files.iter().filter(|path| matches_path_ci(path)).collect();
            if ci.len() == 1 {
                return Ok(ci[0].clone());
            }
            if ci.len() > 1 {
                return Err(
                    "Wiki link is ambiguous or the folder listing is incomplete. Use a root-relative path."
                        .into(),
                );
            }
            return Err("Wiki link target was not found in the open folder.".into());
        }

        let mut candidates: Vec<&String> = files
            .iter()
            .filter(|path| path.rsplit('/').next().is_some_and(matches_path))
            .collect();
        if candidates.is_empty() {
            candidates = files
                .iter()
                .filter(|path| path.rsplit('/').next().is_some_and(matches_path_ci))
                .collect();
        }
        if candidates.is_empty()
            && let Some(alias_paths) = aliases.and_then(|map| map.get(&target_lower))
        {
            candidates = alias_paths
                .iter()
                .filter(|path| {
                    files.binary_search(path).is_ok() || files.iter().any(|f| f == *path)
                })
                .collect();
        }
        if candidates.is_empty() {
            return Err("Wiki link target was not found in the open folder.".into());
        }
        if !complete {
            return Err(
                "Wiki link is ambiguous or the folder listing is incomplete. Use a root-relative path."
                    .into(),
            );
        }
        if candidates.len() == 1 {
            return Ok(candidates[0].clone());
        }
        if is_obsidian_vault
            && let Some(best) = pick_obsidian_candidate(from, &candidates)
        {
            return Ok(best.clone());
        }
        return Err(
            "Wiki link is ambiguous or the folder listing is incomplete. Use a root-relative path."
                .into(),
        );
    }
    crate::okf::resolve(from, reference)
        .map(|(path, _)| path)
        .ok_or_else(|| "The link does not identify a file inside the open folder.".into())
}

/// Return `true` if `actual` tag equals or descends hierarchically from `needle_normalized`.
pub fn tag_matches(actual: &str, needle: &str) -> bool {
    let Some(needle_norm) = normalize_tag(needle) else {
        return false;
    };
    let actual_norm = actual.trim().trim_start_matches('#').trim_matches('/').to_lowercase();
    actual_norm == needle_norm
        || actual_norm
            .strip_prefix(&needle_norm)
            .is_some_and(|rest| rest.starts_with('/'))
}

/// Match a Vault file path against `query`, supporting `type:...`, hierarchical `tag:...`,
/// and case-insensitive path substring searches.
pub fn matches_vault_query(
    path: &str,
    query: &str,
    concept_kind: Option<&str>,
    tags: &[String],
) -> bool {
    if let Some(kind) = query.strip_prefix("type:") {
        let needle = kind.trim().to_lowercase();
        concept_kind.is_some_and(|c| c.to_lowercase().contains(&needle))
    } else if let Some(tag) = query.strip_prefix("tag:") {
        let Some(tag_query) = normalize_tag(tag) else {
            return false;
        };
        tags.iter().any(|actual| tag_matches(actual, &tag_query))
    } else {
        path.to_lowercase().contains(&query.to_lowercase())
    }
}

/// Search `content` lines case-insensitively for `needle_lower`, returning up to `max_per_file` hits.
pub fn search_text_lines(
    path: &str,
    content: &str,
    needle_lower: &str,
    max_per_file: usize,
    excerpt_limit: usize,
) -> Vec<ContentSearchHit> {
    if needle_lower.is_empty() || max_per_file == 0 {
        return Vec::new();
    }
    let mut hits = Vec::new();
    for (index, line) in content.lines().enumerate() {
        if line.to_lowercase().contains(needle_lower) {
            hits.push(ContentSearchHit {
                path: path.to_owned(),
                line: index + 1,
                excerpt: excerpt(line.trim(), excerpt_limit),
            });
            if hits.len() >= max_per_file {
                break;
            }
        }
    }
    hits
}

/// Precomputed tag, alias, backlink, and outgoing-link graph across a Vault folder.
#[derive(Clone, Debug, Default)]
pub struct VaultGraphIndex {
    tags: BTreeMap<String, Vec<String>>,
    aliases: BTreeMap<String, Vec<String>>,
    backlinks: BTreeMap<String, Vec<RichBacklink>>,
    outgoing: BTreeMap<String, Vec<String>>,
}

impl VaultGraphIndex {
    /// Build a Vault link & tag graph from `(relative_path, tags, aliases, raw_links)` records.
    ///
    /// `files` must contain all indexed Vault paths sorted lexicographically.
    pub fn build<'a>(
        files: &[String],
        complete: bool,
        is_obsidian_vault: bool,
        entries: impl IntoIterator<Item = (&'a str, &'a [String], &'a [String], &'a [RawLink])>,
    ) -> Self {
        let mut tags = BTreeMap::<String, Vec<String>>::new();
        let mut aliases = BTreeMap::<String, Vec<String>>::new();
        let mut collected = Vec::<(&'a str, &'a [RawLink])>::new();

        for (path, file_tags, file_aliases, links) in entries {
            if !file_tags.is_empty() {
                tags.insert(path.to_owned(), file_tags.to_vec());
            }
            for alias in file_aliases {
                aliases.entry(alias.clone()).or_default().push(path.to_owned());
            }
            if !links.is_empty() {
                collected.push((path, links));
            }
        }

        let mut backlinks = BTreeMap::<String, Vec<RichBacklink>>::new();
        let mut outgoing = BTreeMap::<String, Vec<String>>::new();

        for (source, links) in collected {
            for link in links {
                let reference = if link.is_wiki {
                    format!("[[{}]]", link.target_raw)
                } else {
                    link.target_raw.clone()
                };
                let Ok(target) = resolve_reference_path(
                    files,
                    complete,
                    is_obsidian_vault,
                    source,
                    &reference,
                    Some(&aliases),
                ) else {
                    continue;
                };
                let target_exists = files.binary_search(&target).is_ok()
                    || files.iter().any(|candidate| candidate == &target);
                if target == source || !target_exists {
                    continue;
                }

                let out_list = outgoing.entry(source.to_owned()).or_default();
                if !out_list.contains(&target) {
                    out_list.push(target.clone());
                }

                let references = backlinks.entry(target).or_default();
                if references
                    .iter()
                    .any(|existing| existing.source_path == source)
                {
                    continue;
                }
                references.push(RichBacklink {
                    source_path: source.to_owned(),
                    heading: link.heading.clone(),
                    line: link.line,
                    excerpt: link.excerpt.clone(),
                });
            }
        }

        for targets in outgoing.values_mut() {
            targets.sort();
            targets.dedup();
        }

        Self {
            tags,
            aliases,
            backlinks,
            outgoing,
        }
    }

    pub fn backlinks_map(&self) -> &BTreeMap<String, Vec<RichBacklink>> {
        &self.backlinks
    }

    pub fn backlinks_rich(&self, relative: &str) -> &[RichBacklink] {
        self.backlinks
            .get(relative)
            .map(Vec::as_slice)
            .unwrap_or_default()
    }

    pub fn backlinks_for(&self, relative: &str) -> Vec<VaultBacklink> {
        self.backlinks_rich(relative)
            .iter()
            .map(|b| VaultBacklink {
                path: b.source_path.clone(),
                line: b.line,
                excerpt: b.excerpt.clone(),
            })
            .collect()
    }

    pub fn outgoing_links_for(&self, relative: &str) -> Vec<String> {
        self.outgoing.get(relative).cloned().unwrap_or_default()
    }

    pub fn tags_for(&self, relative: &str) -> &[String] {
        self.tags
            .get(relative)
            .map(Vec::as_slice)
            .unwrap_or_default()
    }

    pub fn all_tags_map(&self) -> &BTreeMap<String, Vec<String>> {
        &self.tags
    }

    pub fn aliases(&self) -> &BTreeMap<String, Vec<String>> {
        &self.aliases
    }

    /// Every tag across the index plus `extra` per-file tags, sorted by file count desc then name asc.
    pub fn all_tags<'a>(
        &self,
        extra: impl IntoIterator<Item = (&'a str, &'a [String])>,
    ) -> Vec<(String, usize)> {
        let mut counts: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for (path, tags) in &self.tags {
            for tag in tags {
                let normalized = tag.trim_start_matches('#').trim().to_owned();
                if !normalized.is_empty() {
                    counts.entry(normalized).or_default().insert(path.clone());
                }
            }
        }
        for (path, tags) in extra {
            for tag in tags {
                let normalized = tag.trim_start_matches('#').trim().to_owned();
                if !normalized.is_empty() {
                    counts
                        .entry(normalized)
                        .or_default()
                        .insert(path.to_owned());
                }
            }
        }
        let mut items: Vec<(String, usize)> = counts
            .into_iter()
            .map(|(tag, files)| (tag, files.len()))
            .collect();
        items.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        items
    }

    /// Files inside `files` carrying `tag` (including Obsidian hierarchical `a/b` matches).
    pub fn files_with_tag(
        &self,
        files: &[String],
        tag: &str,
        extra: &BTreeMap<String, Vec<String>>,
    ) -> Vec<String> {
        let Some(needle) = normalize_tag(tag) else {
            return Vec::new();
        };
        let mut matched: Vec<String> = files
            .iter()
            .filter(|path| {
                self.tags_for(path)
                    .iter()
                    .any(|actual| tag_matches(actual, &needle))
                    || extra
                        .get(path.as_str())
                        .is_some_and(|tags| tags.iter().any(|actual| tag_matches(actual, &needle)))
            })
            .cloned()
            .collect();
        matched.sort();
        matched
    }
}

/// Extract lightweight ontology metadata for one Vault file purely from in-memory bytes.
pub fn extract_object_meta_from_bytes(relative: &str, bytes: &[u8]) -> VaultObjectMeta {
    let ext = relative
        .rsplit('/')
        .next()
        .and_then(|n| n.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()))
        .unwrap_or_default();
    let kind = BaseObjectKind::from_path(relative);
    let mut meta = VaultObjectMeta::default();

    if matches!(ext.as_str(), "md" | "markdown") {
        if let Ok(content) = std::str::from_utf8(bytes) {
            let (doc_type, title, tags, props) = extract_markdown_frontmatter_props(content);
            meta.doc_type = doc_type;
            meta.title = title;
            meta.tags = tags;
            meta.properties = props;
            if let Ok(Some(bv)) = parse_base_view_markdown(relative, content) {
                meta.base_view = Some(bv);
            }
            if let Ok(Some(sc)) = parse_file_meta_sidecar(relative, content) {
                meta.sidecar = Some(sc);
            }
            if let Ok(Some(cw)) = parse_property_crosswalk(relative, content) {
                meta.crosswalk = Some(cw);
            }
            if let Ok(Some(act)) = parse_ontology_action_markdown(relative, content) {
                meta.ontology_action = Some(act);
            }
        }
        return meta;
    }

    if ext == "base" {
        if let Ok(content) = std::str::from_utf8(bytes)
            && let Ok(bv) = parse_obsidian_base_yaml(relative, content)
        {
            meta.title = Some(bv.title.clone());
            meta.doc_type = Some("base-view".to_owned());
            meta.base_view = Some(bv);
        }
        return meta;
    }

    match kind {
        BaseObjectKind::Pdf => {
            let props = extract_pdf_lightweight_meta(bytes);
            if let Some(PropertyValue::Text(t)) = props.get("title") {
                meta.title = Some(t.clone());
            }
            meta.properties = props;
        }
        BaseObjectKind::Xlsx | BaseObjectKind::Docx | BaseObjectKind::Pptx
            if matches!(ext.as_str(), "xlsx" | "xlsm" | "docx" | "pptx") =>
        {
            let props = extract_ooxml_lightweight_meta(bytes, kind);
            if let Some(PropertyValue::Text(t)) = props.get("title") {
                meta.title = Some(t.clone());
            }
            meta.properties = props;
        }
        BaseObjectKind::Csv => {
            meta.properties = extract_csv_lightweight_meta(bytes);
        }
        _ => {}
    }
    meta
}

/// Assemble unified [`VaultObjectRecord`]s, [`BaseViewSpec`]s, merged [`PropertyCrosswalk`], and
/// [`OntologyActionSpec`]s with consistent layer precedence (`Frontmatter`/`DocumentMeta` <
/// `BindingExtract` < `Credential` < `Sidecar`).
pub fn assemble_vault_ontology<'a>(
    items: impl IntoIterator<Item = VaultObjectInput<'a>>,
    md_tags: &BTreeMap<String, Vec<String>>,
    credentials: &[VaultCredentialSummary],
    extracted_sources: &[VaultExtractedSource],
) -> VaultOntologySnapshot {
    let collected: Vec<VaultObjectInput<'a>> = items.into_iter().collect();
    let mut views = Vec::new();
    let mut sidecars_by_target: BTreeMap<String, FileMetaSidecar> = BTreeMap::new();
    let mut merged_cw: Option<PropertyCrosswalk> = None;
    let mut actions = Vec::new();

    for entry in &collected {
        if let Some(bv) = &entry.meta.base_view {
            views.push(bv.clone());
        }
        if let Some(sc) = &entry.meta.sidecar {
            sidecars_by_target.insert(sc.target_path.clone(), sc.clone());
        }
        if let Some(cw) = &entry.meta.crosswalk {
            match &mut merged_cw {
                Some(existing) => existing.merge(cw),
                None => merged_cw = Some(cw.clone()),
            }
        }
        if let Some(act) = &entry.meta.ontology_action {
            actions.push(act.clone());
        }
    }
    views.sort_by(|a, b| a.title.cmp(&b.title).then_with(|| a.path.cmp(&b.path)));
    actions.sort_by(|a, b| {
        a.title
            .cmp(&b.title)
            .then_with(|| a.id.cmp(&b.id))
            .then_with(|| a.path.cmp(&b.path))
    });

    let cred_by_path: BTreeMap<&str, &VaultCredentialSummary> =
        credentials.iter().map(|c| (c.path.as_str(), c)).collect();
    let extracted_by_path: BTreeMap<&str, &VaultExtractedSource> = extracted_sources
        .iter()
        .map(|e| (e.path.as_str(), e))
        .collect();

    let mut objects = Vec::with_capacity(collected.len());
    for entry in collected {
        let kind = BaseObjectKind::from_path(entry.relative);
        let fallback_title = entry
            .relative
            .rsplit('/')
            .next()
            .unwrap_or(entry.relative)
            .to_owned();
        let mut tags_set: BTreeSet<String> = entry.meta.tags.iter().cloned().collect();
        if let Some(extra) = md_tags.get(entry.relative) {
            for t in extra {
                tags_set.insert(t.clone());
            }
        }

        let mut record = VaultObjectRecord {
            path: entry.relative.to_owned(),
            title: entry.meta.title.clone().unwrap_or(fallback_title),
            kind,
            doc_type: entry.meta.doc_type.clone(),
            sidecar_path: None,
            size_bytes: entry.size_bytes,
            modified_epoch: entry.modified_epoch,
            tags: Vec::new(),
            properties: BTreeMap::new(),
        };

        let base_layer = if kind == BaseObjectKind::Markdown {
            PropertySourceLayer::Frontmatter
        } else {
            PropertySourceLayer::DocumentMeta
        };
        for (k, v) in &entry.meta.properties {
            record.insert_property(k.clone(), v.clone(), base_layer);
        }

        if let Some(extracted) = extracted_by_path.get(entry.relative)
            && let Some(obj) = extracted.payload.data.as_object()
        {
            for (k, v) in obj {
                if let Some(pv) = PropertyValue::from_json(v) {
                    record.insert_property(k.clone(), pv, PropertySourceLayer::BindingExtract);
                }
            }
        }

        if let Some(cred) = cred_by_path.get(entry.relative) {
            for (k, v) in &cred.claims {
                if let Some(pv) = PropertyValue::from_json(v) {
                    record.insert_property(k.clone(), pv, PropertySourceLayer::Credential);
                }
            }
        }

        if let Some(sc) = sidecars_by_target.get(entry.relative) {
            record.sidecar_path = Some(sc.sidecar_path.clone());
            if let Some(title) = &sc.title {
                record.title = title.clone();
            }
            for t in &sc.tags {
                tags_set.insert(t.clone());
            }
            for (k, v) in &sc.properties {
                record.insert_property(k.clone(), v.clone(), PropertySourceLayer::Sidecar);
            }
        }

        record.tags = tags_set.into_iter().collect();
        objects.push(record);
    }

    VaultOntologySnapshot {
        objects,
        views,
        crosswalk: merged_cw,
        actions,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_frontmatter_inline_tags_and_skips_code_and_reserved_okf() {
        let md = "\
---
title: Budget Plan
tags: [Finance/FY26, Ops]
aliases: [予算案, \"Budget 2026\"]
---

Summary #Project/Alpha and [[TargetDoc#Section|Alias]].

```rust
let ignored = \"#NotATag\";
```

See `#inline-code` or ![img #nope](foo.png) and [link #skip](other.md).
";
        let (tags, aliases, links) = extract_markdown_metadata("notes/plan.md", md);
        assert_eq!(tags, vec!["finance/fy26", "ops", "project/alpha"]);
        assert_eq!(aliases, vec!["budget 2026", "予算案"]);
        assert_eq!(links.len(), 2);
        assert!(links[0].is_wiki);
        assert_eq!(links[0].target_raw, "TargetDoc#Section");
        assert!(!links[1].is_wiki);
        assert_eq!(links[1].target_raw, "other.md");

        let okf_index = "---\ntype: Metric\ntags: [Finance]\n---\nBody #InlineTag\n";
        let (index_tags, _, _) = extract_markdown_metadata("index.md", okf_index);
        assert!(index_tags.is_empty());
    }

    #[test]
    fn resolves_wikilinks_aliases_and_obsidian_proximity() {
        let files = vec![
            "a/dup.md".to_owned(),
            "notes/sub/guide.md".to_owned(),
            "notes/sub/hub.md".to_owned(),
            "notes/sub/readme.md".to_owned(),
            "other/dup.md".to_owned(),
            "readme.md".to_owned(),
        ];
        let mut aliases = BTreeMap::new();
        aliases.insert("導入ガイド".to_owned(), vec!["notes/sub/guide.md".to_owned()]);

        assert_eq!(
            resolve_reference_path(&files, true, false, "notes/sub/hub.md", "[[導入ガイド]]", Some(&aliases))
                .unwrap(),
            "notes/sub/guide.md"
        );
        assert_eq!(
            resolve_reference_path(&files, true, false, "notes/sub/hub.md", "[[GUIDE]]", Some(&aliases))
                .unwrap(),
            "notes/sub/guide.md"
        );
        // Without Obsidian proximity, two readme.md candidates are ambiguous; with Obsidian, nearest wins.
        assert!(resolve_reference_path(&files, true, false, "notes/sub/hub.md", "[[readme]]", None).is_err());
        assert_eq!(
            resolve_reference_path(&files, true, true, "notes/sub/hub.md", "[[readme]]", None).unwrap(),
            "notes/sub/readme.md"
        );
        assert!(resolve_reference_path(&files, true, true, "notes/sub/hub.md", "[[dup]]", None).is_err());
        assert_eq!(
            resolve_reference_path(&files, true, true, "notes/sub/hub.md", "../sub/guide.md", None)
                .unwrap(),
            "notes/sub/guide.md"
        );
    }

    #[test]
    fn graph_and_hierarchical_tags_and_queries_match() {
        let files = vec!["a.md".to_owned(), "b.md".to_owned()];
        let (t_a, al_a, l_a) =
            extract_markdown_metadata("a.md", "---\ntags: [Finance/Tax]\n---\nSee [[b]] & [[b]].");
        let (t_b, al_b, l_b) = extract_markdown_metadata("b.md", "Hello world #ops");
        let graph = VaultGraphIndex::build(
            &files,
            true,
            false,
            [
                ("a.md", t_a.as_slice(), al_a.as_slice(), l_a.as_slice()),
                ("b.md", t_b.as_slice(), al_b.as_slice(), l_b.as_slice()),
            ],
        );

        assert_eq!(graph.backlinks_for("b.md").len(), 1);
        assert_eq!(graph.outgoing_links_for("a.md"), vec!["b.md"]);
        assert_eq!(
            graph.files_with_tag(&files, "#finance", &BTreeMap::new()),
            vec!["a.md"]
        );
        assert!(matches_vault_query(
            "a.md",
            "tag:FINANCE",
            Some("Note"),
            graph.tags_for("a.md")
        ));
        assert!(matches_vault_query("a.md", "type:note", Some("Note"), &[]));
        assert!(matches_vault_query("a.md", "a.m", None, &[]));
        assert_eq!(search_text_lines("b.md", "line 1\nHello target\n", "hello", 3, 120)[0].line, 2);
    }

    #[test]
    fn extracts_meta_and_assembles_sidecar_precedence() {
        let note = b"---\ntype: research-note\ntitle: Note Title\nstatus: draft\n---\nBody\n";
        let sidecar = b"---\ntype: file-meta\ntarget: report.pdf\ntitle: Override\nstatus: signed\ntags: [official]\n---\n";
        let m_note = extract_object_meta_from_bytes("notes/n.md", note);
        let m_sc = extract_object_meta_from_bytes("docs/report.pdf.meta.md", sidecar);
        let m_pdf = VaultObjectMeta::default();

        let snap = assemble_vault_ontology(
            [
                VaultObjectInput {
                    relative: "docs/report.pdf",
                    size_bytes: 12,
                    modified_epoch: 100,
                    meta: &m_pdf,
                },
                VaultObjectInput {
                    relative: "notes/n.md",
                    size_bytes: note.len() as u64,
                    modified_epoch: 200,
                    meta: &m_note,
                },
                VaultObjectInput {
                    relative: "docs/report.pdf.meta.md",
                    size_bytes: sidecar.len() as u64,
                    modified_epoch: 200,
                    meta: &m_sc,
                },
            ],
            &BTreeMap::from([("docs/report.pdf".to_owned(), vec!["extra".to_owned()])]),
            &[],
            &[],
        );

        let pdf = snap
            .objects
            .iter()
            .find(|o| o.path == "docs/report.pdf")
            .unwrap();
        assert_eq!(pdf.title, "Override");
        assert_eq!(
            pdf.resolve_value("status", None).map(|v| v.display_text()).as_deref(),
            Some("signed")
        );
        assert_eq!(pdf.tags, vec!["extra", "official"]);
    }
}
