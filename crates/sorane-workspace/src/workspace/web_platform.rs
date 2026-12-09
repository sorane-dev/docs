// SPDX-License-Identifier: AGPL-3.0-only
//! Web/non-desktop Vault fallback helpers for `SoraneWorkspace`.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::{Context, Window};
use ibis_office_shell::editor::BaseEditor;

#[derive(Clone, Debug)]
pub struct ContentSearchHit {
    pub path: String,
    pub line: usize,
    pub excerpt: String,
}

#[derive(Clone, Debug)]
pub struct BacklinkHit {
    pub path: String,
    pub line: usize,
    pub excerpt: String,
}

#[derive(Clone, Debug)]
pub struct GitChange {
    pub path: String,
    pub status: String,
    pub staged: bool,
}

#[derive(Clone, Debug)]
pub struct GitCommit {
    pub short_id: String,
    pub title: String,
    pub date: String,
}

#[derive(Clone, Debug)]
pub struct GitSnapshot {
    pub branch: String,
    pub head_short: String,
    pub changes: Vec<GitChange>,
    pub commits: Vec<GitCommit>,
}

pub fn inspect_git_snapshot(_root: &Path, _limit: usize) -> Option<GitSnapshot> {
    None
}

pub fn same_workspace_file(a: &Path, b: &Path) -> bool {
    a == b
}

#[derive(Clone, Debug)]
pub struct Folder {
    root: PathBuf,
    display_name: String,
    files: Vec<String>,
    contents: std::collections::BTreeMap<String, String>,
    binary_contents: std::collections::BTreeMap<String, Arc<[u8]>>,
    tags_by_file: std::collections::BTreeMap<String, Vec<String>>,
    outgoing_by_file: std::collections::BTreeMap<String, Vec<String>>,
    backlinks_by_file: std::collections::BTreeMap<String, Vec<BacklinkHit>>,
    all_tags_cache: Vec<(String, usize)>,
    profiles: Vec<ibis_formats::form_assist::VaultProfile>,
    credentials: Vec<ibis_formats::form_assist::VaultCredentialSummary>,
    form_mappings: Vec<ibis_formats::form_assist::FormMapping>,
    presentation_requests: Vec<ibis_formats::form_assist::PresentationRequestNote>,
    binding_specs: Vec<ibis_formats::binding_ir::BindingSpec>,
    extracted_sources: Vec<ibis_formats::binding_ir::VaultExtractedSource>,
    base_objects: Vec<ibis_formats::base_view::VaultObjectRecord>,
    base_views: Vec<ibis_formats::base_view::BaseViewSpec>,
    merged_crosswalk: Option<ibis_formats::base_view::PropertyCrosswalk>,
    ontology_actions: Vec<ibis_formats::base_view::OntologyActionSpec>,
    entity_clusters: Vec<ibis_formats::base_view::EntityCluster>,
    data_health: ibis_formats::base_view::DataHealthReport,
    classification_taxonomy: ibis_formats::classification_taxonomy::ClassificationTaxonomy,
}

fn extract_tags(content: &str) -> Vec<String> {
    let mut tags = std::collections::BTreeSet::new();
    for line in content.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with('#') && trimmed.chars().nth(1).is_some_and(char::is_whitespace) {
            continue;
        }
        let bytes = line.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'#' {
                let prev_ok = i == 0 || bytes[i - 1].is_ascii_whitespace() || bytes[i - 1] == b'(';
                if prev_ok {
                    let rest = &line[i + 1..];
                    let tag: String = rest
                        .chars()
                        .take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '-' || *c == '/')
                        .collect();
                    if !tag.is_empty() && !tag.chars().all(|c| c.is_ascii_digit()) {
                        tags.insert(tag);
                    }
                }
            }
            i += 1;
        }
    }
    tags.into_iter().collect()
}

fn resolve_target(target_raw: &str, files: &[String]) -> Option<String> {
    let base = target_raw
        .split('#')
        .next()
        .unwrap_or(target_raw)
        .split('|')
        .next()
        .unwrap_or(target_raw)
        .trim()
        .trim_start_matches("./")
        .trim_start_matches('/');
    if base.is_empty() {
        return None;
    }
    let lower = base.to_ascii_lowercase();
    let with_md = if lower.ends_with(".md") || lower.ends_with(".lawtext") {
        lower.clone()
    } else {
        format!("{lower}.md")
    };
    if let Some(exact) = files.iter().find(|f| {
        let fl = f.to_ascii_lowercase();
        fl == lower || fl == with_md
    }) {
        return Some(exact.clone());
    }
    files
        .iter()
        .find(|f| {
            let name = Path::new(f)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            let stem = Path::new(f)
                .file_stem()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            name == lower || name == with_md || stem == lower
        })
        .cloned()
}

fn extract_links(content: &str, files: &[String]) -> Vec<(String, usize, String)> {
    let mut out = Vec::new();
    for (idx, line) in content.lines().enumerate() {
        let line_no = idx + 1;
        let excerpt = line.trim().chars().take(120).collect::<String>();
        let mut rest = line;
        while let Some(start) = rest.find("[[") {
            let after = &rest[start + 2..];
            if let Some(end) = after.find("]]") {
                let raw = &after[..end];
                if let Some(resolved) = resolve_target(raw, files) {
                    out.push((resolved, line_no, excerpt.clone()));
                }
                rest = &after[end + 2..];
            } else {
                break;
            }
        }
        let mut mrest = line;
        while let Some(mid) = mrest.find("](") {
            let after = &mrest[mid + 2..];
            if let Some(end) = after.find(')') {
                let raw = after[..end].trim();
                if !raw.starts_with("http://") && !raw.starts_with("https://") && !raw.starts_with('#')
                    && let Some(resolved) = resolve_target(raw, files)
                {
                    out.push((resolved, line_no, excerpt.clone()));
                }
                mrest = &after[end + 1..];
            } else {
                break;
            }
        }
    }
    out
}

impl Folder {
    pub fn scan_dir(root: &Path) -> Result<Self, String> {
        Ok(Self {
            display_name: root
                .file_name()
                .and_then(|n| n.to_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("soraneDocs")
                .to_string(),
            root: root.to_path_buf(),
            files: Vec::new(),
            contents: std::collections::BTreeMap::new(),
            binary_contents: std::collections::BTreeMap::new(),
            tags_by_file: std::collections::BTreeMap::new(),
            outgoing_by_file: std::collections::BTreeMap::new(),
            backlinks_by_file: std::collections::BTreeMap::new(),
            all_tags_cache: Vec::new(),
            profiles: Vec::new(),
            credentials: Vec::new(),
            form_mappings: Vec::new(),
            presentation_requests: Vec::new(),
            binding_specs: Vec::new(),
            extracted_sources: Vec::new(),
            base_objects: Vec::new(),
            base_views: Vec::new(),
            merged_crosswalk: None,
            ontology_actions: Vec::new(),
            entity_clusters: Vec::new(),
            data_health: ibis_formats::base_view::DataHealthReport::default(),
            classification_taxonomy:
                ibis_formats::classification_taxonomy::ClassificationTaxonomy::builtin_default(),
        })
    }

    pub fn from_web_files(
        root: PathBuf,
        display_name: String,
        files: Vec<String>,
        contents: std::collections::BTreeMap<String, String>,
    ) -> Self {
        Self::from_web_files_with_binaries(
            root,
            display_name,
            files,
            contents,
            std::collections::BTreeMap::new(),
        )
    }

    pub fn from_web_files_with_binaries(
        root: PathBuf,
        display_name: String,
        mut files: Vec<String>,
        contents: std::collections::BTreeMap<String, String>,
        binary_contents: std::collections::BTreeMap<String, Arc<[u8]>>,
    ) -> Self {
        files.sort();
        files.dedup();
        let mut folder = Self {
            root,
            display_name,
            files,
            contents,
            binary_contents,
            tags_by_file: std::collections::BTreeMap::new(),
            outgoing_by_file: std::collections::BTreeMap::new(),
            backlinks_by_file: std::collections::BTreeMap::new(),
            all_tags_cache: Vec::new(),
            profiles: Vec::new(),
            credentials: Vec::new(),
            form_mappings: Vec::new(),
            presentation_requests: Vec::new(),
            binding_specs: Vec::new(),
            extracted_sources: Vec::new(),
            base_objects: Vec::new(),
            base_views: Vec::new(),
            merged_crosswalk: None,
            ontology_actions: Vec::new(),
            entity_clusters: Vec::new(),
            data_health: ibis_formats::base_view::DataHealthReport::default(),
            classification_taxonomy:
                ibis_formats::classification_taxonomy::ClassificationTaxonomy::builtin_default(),
        };
        folder.rebuild_index();
        folder
    }

    pub fn is_connected_web_vault(&self) -> bool {
        self.root.to_string_lossy().starts_with("sorane-web://")
    }

    /// Open the bundled synthetic Research Vault purely in memory for zero-install Web demos.
    pub fn open_bundled_sample_vault() -> Self {
        let mut files = Vec::new();
        let mut contents = std::collections::BTreeMap::new();
        for (rel, text) in ibis_formats::base_view::bundled_research_sample_vault_files() {
            files.push(rel.to_owned());
            contents.insert(rel.to_owned(), text.to_owned());
        }
        Self::from_web_files(
            PathBuf::from("/sample-research-vault"),
            "research-vault (サンプル)".to_owned(),
            files,
            contents,
        )
    }

    pub fn with_hydrated_file(&self, rel_path: String, content: String) -> Self {
        let mut files = self.files.clone();
        if !files.contains(&rel_path) {
            files.push(rel_path.clone());
        }
        let mut contents = self.contents.clone();
        let mut binary_contents = self.binary_contents.clone();
        binary_contents.remove(&rel_path);
        contents.insert(rel_path, content);
        Self::from_web_files_with_binaries(
            self.root.clone(),
            self.display_name.clone(),
            files,
            contents,
            binary_contents,
        )
    }

    pub fn with_hydrated_bytes(&self, rel_path: String, bytes: Vec<u8>) -> Self {
        let mut files = self.files.clone();
        if !files.contains(&rel_path) {
            files.push(rel_path.clone());
        }
        let mut contents = self.contents.clone();
        let mut binary_contents = self.binary_contents.clone();
        if let Ok(text) = std::str::from_utf8(&bytes) {
            binary_contents.remove(&rel_path);
            contents.insert(rel_path, text.to_owned());
        } else {
            contents.remove(&rel_path);
            binary_contents.insert(rel_path, Arc::from(bytes.into_boxed_slice()));
        }
        Self::from_web_files_with_binaries(
            self.root.clone(),
            self.display_name.clone(),
            files,
            contents,
            binary_contents,
        )
    }

    pub fn with_renamed_entry(
        &self,
        old_rel: &str,
        new_rel: &str,
        is_dir: bool,
    ) -> (Self, Vec<(String, Vec<u8>)>, Vec<String>, usize) {
        let prefix = format!("{old_rel}/");
        let rewrite = |path: &str| -> String {
            if is_dir {
                if let Some(rest) = path.strip_prefix(&prefix) {
                    format!("{new_rel}/{rest}")
                } else {
                    path.to_owned()
                }
            } else if path == old_rel {
                new_rel.to_owned()
            } else {
                path.to_owned()
            }
        };
        let mut deleted_old_paths: Vec<String> = Vec::new();
        let files: Vec<String> = self
            .files
            .iter()
            .map(|p| {
                let next = rewrite(p);
                if next != *p {
                    deleted_old_paths.push(p.clone());
                }
                next
            })
            .collect();
        let mut contents = std::collections::BTreeMap::new();
        let mut binary_contents = std::collections::BTreeMap::new();
        let mut changed_files: Vec<(String, Vec<u8>)> = Vec::new();
        let mut rewritten_links: usize = 0;
        for (k, v) in &self.contents {
            let new_key = rewrite(k);
            let moved = new_key != *k;
            if moved && !deleted_old_paths.contains(k) {
                deleted_old_paths.push(k.clone());
            }
            let lower = new_key.to_ascii_lowercase();
            let (updated, count) = if lower.ends_with(".md") || lower.ends_with(".markdown") {
                crate::session::rewrite_markdown_links_for_rename(v, old_rel, new_rel, is_dir)
            } else {
                (v.clone(), 0)
            };
            rewritten_links += count;
            if moved || count > 0 {
                changed_files.push((new_key.clone(), updated.as_bytes().to_vec()));
            }
            contents.insert(new_key, updated);
        }
        for (k, v) in &self.binary_contents {
            let new_key = rewrite(k);
            if new_key != *k {
                if !deleted_old_paths.contains(k) {
                    deleted_old_paths.push(k.clone());
                }
                changed_files.push((new_key.clone(), v.to_vec()));
            }
            binary_contents.insert(new_key, v.clone());
        }
        (
            Self::from_web_files_with_binaries(
                self.root.clone(),
                self.display_name.clone(),
                files,
                contents,
                binary_contents,
            ),
            changed_files,
            deleted_old_paths,
            rewritten_links,
        )
    }

    pub fn removed_entries_for(
        &self,
        target_rel: &str,
        is_dir: bool,
    ) -> Vec<(String, Option<Vec<u8>>)> {
        let prefix = format!("{target_rel}/");
        let matches = |path: &str| -> bool {
            if is_dir {
                path.starts_with(&prefix) || path == target_rel
            } else {
                path == target_rel
            }
        };
        let mut seen = std::collections::BTreeSet::new();
        let mut out = Vec::new();
        for p in &self.files {
            if matches(p) && seen.insert(p.clone()) {
                out.push((p.clone(), self.bytes_for(p)));
            }
        }
        for k in self.contents.keys() {
            if matches(k) && seen.insert(k.clone()) {
                out.push((k.clone(), self.bytes_for(k)));
            }
        }
        for k in self.binary_contents.keys() {
            if matches(k) && seen.insert(k.clone()) {
                out.push((k.clone(), self.bytes_for(k)));
            }
        }
        if out.is_empty() && !is_dir {
            out.push((target_rel.to_owned(), None));
        }
        out
    }

    pub fn with_removed_entry(&self, target_rel: &str, is_dir: bool) -> Self {
        let prefix = format!("{target_rel}/");
        let keep = |path: &str| -> bool {
            if is_dir {
                !path.starts_with(&prefix) && path != target_rel
            } else {
                path != target_rel
            }
        };
        let files: Vec<String> = self.files.iter().filter(|p| keep(p)).cloned().collect();
        let contents: std::collections::BTreeMap<String, String> = self
            .contents
            .iter()
            .filter(|(k, _)| keep(k))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let binary_contents: std::collections::BTreeMap<String, Arc<[u8]>> = self
            .binary_contents
            .iter()
            .filter(|(k, _)| keep(k))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        Self::from_web_files_with_binaries(
            self.root.clone(),
            self.display_name.clone(),
            files,
            contents,
            binary_contents,
        )
    }

    pub fn content_for(&self, rel: &str) -> Option<&str> {
        self.contents.get(rel).map(String::as_str)
    }

    pub fn binary_for(&self, rel: &str) -> Option<&Arc<[u8]>> {
        self.binary_contents.get(rel)
    }

    pub fn bytes_for(&self, rel: &str) -> Option<Vec<u8>> {
        if let Some(bin) = self.binary_contents.get(rel) {
            return Some(bin.to_vec());
        }
        self.contents.get(rel).map(|s| s.as_bytes().to_vec())
    }

    pub fn cached_contents(&self) -> &std::collections::BTreeMap<String, String> {
        &self.contents
    }

    pub fn cached_binaries(&self) -> &std::collections::BTreeMap<String, Arc<[u8]>> {
        &self.binary_contents
    }

    fn rebuild_index(&mut self) {
        let mut tag_counts = std::collections::BTreeMap::<String, usize>::new();
        self.tags_by_file.clear();
        self.outgoing_by_file.clear();
        self.backlinks_by_file.clear();
        self.profiles.clear();
        self.credentials.clear();
        self.form_mappings.clear();
        self.presentation_requests.clear();
        self.binding_specs.clear();
        self.extracted_sources.clear();

        let mut file_pairs: Vec<(&str, &[u8])> = self
            .contents
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_bytes()))
            .collect();
        for (k, v) in &self.binary_contents {
            if !self.contents.contains_key(k) {
                file_pairs.push((k.as_str(), v.as_ref()));
            }
        }
        let indexed = ibis_formats::base_view::index_in_memory_vault_files(&file_pairs);
        self.classification_taxonomy =
            ibis_formats::classification_taxonomy::ClassificationTaxonomy::resolve_from_in_memory_files(
                &file_pairs,
            );
        self.base_objects = indexed.objects;
        self.base_views = indexed.views;
        self.merged_crosswalk = indexed.crosswalk;
        self.ontology_actions = indexed.actions;
        self.entity_clusters = ibis_formats::base_view::resolve_vault_entities(
            &self.base_objects,
            self.merged_crosswalk.as_ref(),
            ibis_formats::base_view::DEFAULT_ENTITY_KEYS,
        );
        self.data_health = ibis_formats::base_view::audit_vault_data_health_with_taxonomy(
            &self.base_objects,
            self.merged_crosswalk.as_ref(),
            0,
            90,
            Some(&self.classification_taxonomy),
        );

        let mut spec_pairs: Vec<(String, ibis_formats::binding_ir::BindingSpec)> = Vec::new();
        for (rel, content) in &self.contents {
            if ibis_formats::binding_ir::is_vault_binding_spec_path(rel)
                && let Some(spec) =
                    ibis_formats::binding_ir::load_vault_binding_spec(rel, content.as_bytes())
            {
                spec_pairs.push((rel.clone(), spec));
            }
        }
        if !spec_pairs.is_empty() {
            for (rel, raw_bytes) in &file_pairs {
                let ext = Path::new(*rel)
                    .extension()
                    .and_then(|e| e.to_str())
                    .map(str::to_ascii_lowercase)
                    .unwrap_or_default();
                if matches!(ext.as_str(), "xml" | "xlsx")
                    && let Some(src) = ibis_formats::binding_ir::extract_vault_source_bytes(
                        rel,
                        &ext,
                        raw_bytes,
                        &spec_pairs,
                    )
                {
                    self.extracted_sources.push(src);
                }
            }
        }
        self.binding_specs = spec_pairs.into_iter().map(|(_, s)| s).collect();

        for (rel, bin) in &self.binary_contents {
            if self.contents.contains_key(rel) {
                continue;
            }
            let ext = Path::new(rel)
                .extension()
                .and_then(|e| e.to_str())
                .map(str::to_ascii_lowercase)
                .unwrap_or_default();
            if matches!(ext.as_str(), "sd-jwt" | "mdoc")
                && let Some(summary) =
                    ibis_formats::form_assist::parse_credential_bytes(rel, &ext, bin.as_ref())
            {
                self.credentials.push(summary);
            }
        }

        for (rel, content) in &self.contents {
            let ext = Path::new(rel)
                .extension()
                .and_then(|e| e.to_str())
                .map(str::to_ascii_lowercase)
                .unwrap_or_default();

            if matches!(ext.as_str(), "sd-jwt" | "mdoc") {
                if let Some(summary) = ibis_formats::form_assist::parse_credential_bytes(
                    rel,
                    &ext,
                    content.as_bytes(),
                ) {
                    self.credentials.push(summary);
                }
                continue;
            }

            if matches!(ext.as_str(), "md" | "markdown") {
                if let Some(profile) =
                    ibis_formats::form_assist::parse_profile_markdown(rel, content)
                {
                    self.profiles.push(profile);
                }
                if let Some(mapping) =
                    ibis_formats::form_assist::parse_form_mapping_markdown(rel, content)
                {
                    self.form_mappings.push(mapping);
                }
                if let Some(req) =
                    ibis_formats::form_assist::parse_presentation_request_markdown(rel, content)
                {
                    self.presentation_requests.push(req);
                }
            }

            let tags = extract_tags(content);
            for t in &tags {
                *tag_counts.entry(t.clone()).or_default() += 1;
            }
            self.tags_by_file.insert(rel.clone(), tags);

            let links = extract_links(content, &self.files);
            let mut outgoing = Vec::new();
            for (target, line, excerpt) in links {
                if target != *rel && !outgoing.contains(&target) {
                    outgoing.push(target.clone());
                }
                self.backlinks_by_file.entry(target).or_default().push(BacklinkHit {
                    path: rel.clone(),
                    line,
                    excerpt,
                });
            }
            self.outgoing_by_file.insert(rel.clone(), outgoing);
        }

        let mut all_tags: Vec<(String, usize)> = tag_counts.into_iter().collect();
        all_tags.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        self.all_tags_cache = all_tags;
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn display_name(&self) -> String {
        self.display_name.clone()
    }

    pub fn files(&self) -> &[String] {
        &self.files
    }

    pub fn has_git(&self) -> bool {
        false
    }

    pub fn relative_path_for(&self, path: &Path) -> Option<String> {
        if let Ok(stripped) = path.strip_prefix(&self.root) {
            let rel = stripped.to_string_lossy().replace('\\', "/");
            if !rel.is_empty() {
                return Some(rel);
            }
        }
        let s = path.to_string_lossy().replace('\\', "/");
        if self.files.iter().any(|f| f == &s) {
            return Some(s);
        }
        None
    }

    pub fn matches_query(&self, rel: &str, query: &str) -> bool {
        rel.to_lowercase().contains(query)
    }

    pub fn resolve_file_path(&self, relative: &str) -> Result<PathBuf, String> {
        let trimmed = relative.trim().trim_start_matches('/');
        if trimmed.is_empty()
            || Path::new(trimmed)
                .components()
                .any(|c| matches!(c, std::path::Component::ParentDir))
        {
            return Err(format!("invalid relative path: {relative}"));
        }
        Ok(self.root.join(trimmed))
    }

    pub fn search_content(&self, query: &str, limit: usize) -> Vec<ContentSearchHit> {
        let needle = query.trim().to_lowercase();
        if needle.is_empty() || limit == 0 {
            return Vec::new();
        }
        let mut hits = Vec::new();
        for (rel, content) in &self.contents {
            for (idx, line) in content.lines().enumerate() {
                if line.to_lowercase().contains(&needle) {
                    hits.push(ContentSearchHit {
                        path: rel.clone(),
                        line: idx + 1,
                        excerpt: line.trim().chars().take(120).collect(),
                    });
                    if hits.len() >= limit {
                        return hits;
                    }
                }
            }
        }
        hits
    }

    pub fn files_with_tag(&self, tag: &str) -> Vec<String> {
        self.tags_by_file
            .iter()
            .filter(|(_, tags)| tags.iter().any(|t| t == tag))
            .map(|(rel, _)| rel.clone())
            .collect()
    }

    pub fn tags_for(&self, rel: &str) -> Vec<String> {
        self.tags_by_file.get(rel).cloned().unwrap_or_default()
    }

    pub fn all_tags(&self) -> Vec<(String, usize)> {
        self.all_tags_cache.clone()
    }

    pub fn backlinks_for(&self, rel: &str) -> Vec<BacklinkHit> {
        self.backlinks_by_file.get(rel).cloned().unwrap_or_default()
    }

    pub fn outgoing_links_for(&self, rel: &str) -> Vec<String> {
        self.outgoing_by_file.get(rel).cloned().unwrap_or_default()
    }

    pub fn vault_profiles(&self) -> &[ibis_formats::form_assist::VaultProfile] {
        &self.profiles
    }

    pub fn vault_credentials(&self) -> &[ibis_formats::form_assist::VaultCredentialSummary] {
        &self.credentials
    }

    pub fn vault_form_mappings(&self) -> &[ibis_formats::form_assist::FormMapping] {
        &self.form_mappings
    }

    pub fn vault_presentation_requests(
        &self,
    ) -> &[ibis_formats::form_assist::PresentationRequestNote] {
        &self.presentation_requests
    }

    pub fn vault_binding_specs(&self) -> &[ibis_formats::binding_ir::BindingSpec] {
        &self.binding_specs
    }

    pub fn vault_extracted_sources(
        &self,
    ) -> &[ibis_formats::binding_ir::VaultExtractedSource] {
        &self.extracted_sources
    }

    pub fn base_objects(&self) -> &[ibis_formats::base_view::VaultObjectRecord] {
        &self.base_objects
    }

    pub fn base_views(&self) -> &[ibis_formats::base_view::BaseViewSpec] {
        &self.base_views
    }

    pub fn merged_crosswalk(&self) -> Option<&ibis_formats::base_view::PropertyCrosswalk> {
        self.merged_crosswalk.as_ref()
    }

    pub fn ontology_actions(&self) -> &[ibis_formats::base_view::OntologyActionSpec] {
        &self.ontology_actions
    }

    pub fn entity_clusters(&self) -> &[ibis_formats::base_view::EntityCluster] {
        &self.entity_clusters
    }

    pub fn data_health(&self) -> &ibis_formats::base_view::DataHealthReport {
        &self.data_health
    }

    pub fn classification_taxonomy(
        &self,
    ) -> &ibis_formats::classification_taxonomy::ClassificationTaxonomy {
        &self.classification_taxonomy
    }

    pub fn save_sidecar_meta(
        &self,
        _target_relative: &str,
        _status: Option<&str>,
        _topic: Option<&str>,
        _tags: &[String],
        _title: Option<&str>,
    ) -> Result<PathBuf, String> {
        Err("WASM Vault ではサイドカー書き戻しは with_updated_object_properties_persisted を使用します".to_owned())
    }

    pub fn vault_db_path(&self) -> Option<PathBuf> {
        None
    }

    pub fn save_object_meta(
        &self,
        _target_relative: &str,
        _status: Option<&str>,
        _topic: Option<&str>,
        _tags: &[String],
        _title: Option<&str>,
    ) -> Result<PathBuf, String> {
        Err("WASM Vault では属性書き戻しは with_updated_object_properties_persisted を使用します".to_owned())
    }

    pub fn set_object_properties(
        &self,
        _target_relative: &str,
        _updates: &std::collections::BTreeMap<String, Option<ibis_formats::base_view::PropertyValue>>,
        _tags_override: Option<&[String]>,
    ) -> Result<PathBuf, String> {
        Err("この環境の Vault では属性書き戻しは with_updated_object_properties_persisted を使用します".to_owned())
    }

    /// Update Markdown frontmatter or create/update a non-destructive `.meta.md` sidecar
    /// purely in memory, returning `(updated_folder, written_rel, written_content)`.
    pub fn with_updated_object_properties_persisted(
        &self,
        target_relative: &str,
        updates: &std::collections::BTreeMap<String, Option<ibis_formats::base_view::PropertyValue>>,
        tags_override: Option<&[String]>,
    ) -> Result<(Self, String, String), String> {
        use ibis_formats::base_view::{
            FileMetaSidecar, default_sidecar_path, parse_file_meta_sidecar,
            render_file_meta_sidecar, update_markdown_frontmatter_props,
        };
        let lower = target_relative.to_ascii_lowercase();
        let mut files = self.files.clone();
        let mut contents = self.contents.clone();

        let (written_rel, written_text) = if lower.ends_with(".md") || lower.ends_with(".markdown")
        {
            let existing = contents
                .get(target_relative)
                .cloned()
                .unwrap_or_default();
            let updated = update_markdown_frontmatter_props(&existing, updates, tags_override);
            if !files.iter().any(|f| f == target_relative) {
                files.push(target_relative.to_owned());
            }
            contents.insert(target_relative.to_owned(), updated.clone());
            (target_relative.to_owned(), updated)
        } else {
            let sidecar_rel = self
                .base_objects
                .iter()
                .find(|o| o.path == target_relative)
                .and_then(|o| o.sidecar_path.clone())
                .unwrap_or_else(|| default_sidecar_path(target_relative));
            let existing_text = contents.get(&sidecar_rel).cloned();
            let mut sidecar = existing_text
                .as_deref()
                .and_then(|txt| parse_file_meta_sidecar(&sidecar_rel, txt).ok().flatten())
                .unwrap_or_else(|| FileMetaSidecar {
                    sidecar_path: sidecar_rel.clone(),
                    target_path: target_relative.to_owned(),
                    target_sha256: None,
                    title: None,
                    tags: Vec::new(),
                    properties: std::collections::BTreeMap::new(),
                });
            if let Some(tags) = tags_override {
                sidecar.tags = tags.to_vec();
            }
            for (k, v) in updates {
                if let Some(val) = v {
                    sidecar.properties.insert(k.clone(), val.clone());
                } else {
                    sidecar.properties.remove(k);
                }
            }
            let rendered = render_file_meta_sidecar(&sidecar, existing_text.as_deref());
            if !files.iter().any(|f| f == &sidecar_rel) {
                files.push(sidecar_rel.clone());
            }
            contents.insert(sidecar_rel.clone(), rendered.clone());
            (sidecar_rel, rendered)
        };

        Ok((
            Self::from_web_files_with_binaries(
                self.root.clone(),
                self.display_name.clone(),
                files,
                contents,
                self.binary_contents.clone(),
            ),
            written_rel,
            written_text,
        ))
    }

    pub fn with_updated_object_properties(
        &self,
        target_relative: &str,
        updates: &std::collections::BTreeMap<String, Option<ibis_formats::base_view::PropertyValue>>,
        tags_override: Option<&[String]>,
    ) -> Result<Self, String> {
        self.with_updated_object_properties_persisted(target_relative, updates, tags_override)
            .map(|(folder, _, _)| folder)
    }

    pub fn with_saved_crosswalk_alias(
        &self,
        canonical_key: &str,
        alias_key: &str,
        label: Option<&str>,
    ) -> Result<(Self, String, String), String> {
        use ibis_formats::base_view::{
            CrosswalkPropertyDef, PropertyCrosswalk, normalize_key, parse_property_crosswalk,
            render_property_crosswalk,
        };
        let canonical = normalize_key(canonical_key);
        let alias = normalize_key(alias_key);
        if canonical.is_empty() || alias.is_empty() || canonical == alias {
            return Err("統合元と統合先のキーを正しく指定してください".to_owned());
        }
        let target_rel = self
            .merged_crosswalk()
            .map(|cw| cw.path.clone())
            .filter(|p| !p.is_empty())
            .unwrap_or_else(|| "ontology-crosswalk.md".to_owned());
        let mut cw = self
            .contents
            .get(&target_rel)
            .and_then(|txt| parse_property_crosswalk(&target_rel, txt).ok().flatten())
            .unwrap_or_else(|| PropertyCrosswalk {
                path: target_rel.clone(),
                title: "Vault 共通語彙 (Crosswalk)".to_owned(),
                properties: std::collections::BTreeMap::new(),
            });
        let entry = cw
            .properties
            .entry(canonical)
            .or_insert_with(|| CrosswalkPropertyDef {
                label: label.map(str::to_owned),
                value_type: None,
                aliases: Vec::new(),
                options: Vec::new(),
            });
        if entry.label.is_none() {
            entry.label = label.map(str::to_owned);
        }
        if !entry.aliases.contains(&alias) {
            entry.aliases.push(alias);
        }
        let rendered = render_property_crosswalk(&cw);
        let updated = self.with_hydrated_file(target_rel.clone(), rendered.clone());
        Ok((updated, target_rel, rendered))
    }

    pub fn save_crosswalk_alias(
        &self,
        _canonical_key: &str,
        _alias_key: &str,
        _label: Option<&str>,
    ) -> Result<PathBuf, String> {
        Err("WASM Vault では with_saved_crosswalk_alias を使用します".to_owned())
    }

    pub fn with_saved_base_view(
        &self,
        file_name: &str,
        spec: &ibis_formats::base_view::BaseViewSpec,
    ) -> Result<(Self, String, String), String> {
        let clean = file_name.trim().trim_start_matches('/');
        if clean.is_empty() || clean.contains("..") {
            return Err("無効なビューファイル名です".to_owned());
        }
        let rel = if clean.ends_with(".base.md") {
            clean.to_owned()
        } else {
            format!("{clean}.base.md")
        };
        let rendered = ibis_formats::base_view::render_base_view_markdown(spec);
        let updated = self.with_hydrated_file(rel.clone(), rendered.clone());
        Ok((updated, rel, rendered))
    }

    pub fn save_base_view(
        &self,
        _file_name: &str,
        _spec: &ibis_formats::base_view::BaseViewSpec,
    ) -> Result<PathBuf, String> {
        Err("WASM Vault では with_saved_base_view を使用します".to_owned())
    }

    pub fn related_objects_for(
        &self,
        relative: &str,
        limit: usize,
    ) -> Vec<ibis_formats::base_view::RelatedObjectHit> {
        let Some(target) = self.base_objects.iter().find(|o| o.path == relative) else {
            return Vec::new();
        };
        ibis_formats::base_view::find_related_objects(
            target,
            &self.base_objects,
            self.merged_crosswalk.as_ref(),
            limit,
        )
    }

    pub fn with_unified_entity_variants(
        &self,
        canonical_id: &str,
        canonical_label: &str,
    ) -> Result<(Self, Vec<(String, String)>, usize), String> {
        use ibis_formats::base_view::{
            DEFAULT_ENTITY_KEYS, FileMetaSidecar, PropertyValue, parse_file_meta_sidecar,
            plan_entity_unification, render_file_meta_sidecar, resolve_vault_entities,
            update_markdown_frontmatter_props,
        };
        let clusters = resolve_vault_entities(
            &self.base_objects,
            self.merged_crosswalk.as_ref(),
            DEFAULT_ENTITY_KEYS,
        );
        let Some(cluster) = clusters.iter().find(|c| c.canonical_id == canonical_id) else {
            return Ok((self.clone(), Vec::new(), 0));
        };
        let plan = plan_entity_unification(cluster, canonical_label, &self.base_objects);
        let mut files = self.files.clone();
        let mut contents = self.contents.clone();
        let mut written: Vec<(String, String)> = Vec::new();
        let mut applied = 0usize;
        for change in &plan.changes {
            if !change.is_sidecar {
                let Some(existing) = contents.get(&change.target_write_path).cloned() else {
                    continue;
                };
                let mut updates = std::collections::BTreeMap::new();
                updates.insert(
                    change.property_key.clone(),
                    Some(PropertyValue::Text(change.new_value.clone())),
                );
                let updated = update_markdown_frontmatter_props(&existing, &updates, None);
                contents.insert(change.target_write_path.clone(), updated.clone());
                written.push((change.target_write_path.clone(), updated));
                applied += 1;
            } else {
                let existing_text = contents.get(&change.target_write_path).cloned();
                let mut sidecar = existing_text
                    .as_deref()
                    .and_then(|txt| {
                        parse_file_meta_sidecar(&change.target_write_path, txt)
                            .ok()
                            .flatten()
                    })
                    .unwrap_or_else(|| FileMetaSidecar {
                        sidecar_path: change.target_write_path.clone(),
                        target_path: change.path.clone(),
                        target_sha256: None,
                        title: None,
                        tags: Vec::new(),
                        properties: std::collections::BTreeMap::new(),
                    });
                sidecar.properties.insert(
                    change.property_key.clone(),
                    PropertyValue::Text(change.new_value.clone()),
                );
                let rendered = render_file_meta_sidecar(&sidecar, existing_text.as_deref());
                if !files.iter().any(|f| f == &change.target_write_path) {
                    files.push(change.target_write_path.clone());
                }
                contents.insert(change.target_write_path.clone(), rendered.clone());
                written.push((change.target_write_path.clone(), rendered));
                applied += 1;
            }
        }
        let updated = Self::from_web_files_with_binaries(
            self.root.clone(),
            self.display_name.clone(),
            files,
            contents,
            self.binary_contents.clone(),
        );
        Ok((updated, written, applied))
    }

    pub fn unify_entity_variants(
        &self,
        _canonical_id: &str,
        _canonical_label: &str,
    ) -> Result<usize, String> {
        Err("WASM Vault では with_unified_entity_variants を使用します".to_owned())
    }

    pub fn matching_binding_specs_for_sheet(
        &self,
        presentation: &ibis_doc_model::Presentation,
        slide: ibis_doc_model::SlideId,
        file_sha256: Option<&str>,
    ) -> Vec<ibis_formats::binding_ir::BindingSpec> {
        let mut scored: Vec<(u32, ibis_formats::binding_ir::BindingSpec)> = self
            .binding_specs
            .iter()
            .filter_map(|s| {
                ibis_formats::binding_ir::score_binding_spec_for_sheet(
                    s,
                    presentation,
                    slide,
                    file_sha256,
                )
                .map(|score| (score, s.clone()))
            })
            .collect();
        scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.id.cmp(&b.1.id)));
        scored.into_iter().map(|(_, s)| s).collect()
    }

    pub fn matching_form_mappings_for_sheet(
        &self,
        presentation: &ibis_doc_model::Presentation,
        slide: ibis_doc_model::SlideId,
        file_sha256: Option<&str>,
    ) -> Vec<ibis_formats::form_assist::FormMapping> {
        let mut scored: Vec<(u32, ibis_formats::form_assist::FormMapping)> = self
            .form_mappings
            .iter()
            .filter_map(|m| {
                ibis_formats::form_assist::score_form_mapping_match(
                    m,
                    presentation,
                    slide,
                    file_sha256,
                )
                .map(|score| (score, m.clone()))
            })
            .collect();
        scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.path.cmp(&b.1.path)));
        scored.into_iter().map(|(_, m)| m).collect()
    }
}

pub trait SlideEditorWebExt {
    fn has_git_workspace(&self) -> bool;
    fn attach_vault_folder(
        &mut self,
        _folder: Option<Arc<Folder>>,
        _window: &mut Window,
        _cx: &mut Context<BaseEditor>,
    );
    #[cfg(target_family = "wasm")]
    fn open_path(
        &mut self,
        _path: PathBuf,
        _line: Option<usize>,
        _window: &mut Window,
        _cx: &mut Context<BaseEditor>,
    );
    fn open_git_workspace_for_root(
        &mut self,
        _root: PathBuf,
        _window: &mut Window,
        _cx: &mut Context<BaseEditor>,
    );
    #[cfg(target_family = "wasm")]
    fn shows_path(&self, _path: &Path) -> bool;
}

impl SlideEditorWebExt for BaseEditor {
    fn has_git_workspace(&self) -> bool {
        false
    }

    fn attach_vault_folder(
        &mut self,
        _folder: Option<Arc<Folder>>,
        _window: &mut Window,
        _cx: &mut Context<BaseEditor>,
    ) {
    }

    #[cfg(target_family = "wasm")]
    fn open_path(
        &mut self,
        _path: PathBuf,
        _line: Option<usize>,
        _window: &mut Window,
        _cx: &mut Context<BaseEditor>,
    ) {
    }

    fn open_git_workspace_for_root(
        &mut self,
        _root: PathBuf,
        _window: &mut Window,
        _cx: &mut Context<BaseEditor>,
    ) {
    }

    #[cfg(target_family = "wasm")]
    fn shows_path(&self, _path: &Path) -> bool {
        false
    }
}
