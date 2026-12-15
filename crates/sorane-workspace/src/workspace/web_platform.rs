// SPDX-License-Identifier: AGPL-3.0-only
//! Web/non-desktop Vault fallback helpers for `SoraneWorkspace`.

#![cfg_attr(
    any(target_os = "linux", target_os = "macos", target_os = "windows"),
    allow(dead_code) // Compiled on desktop only under cfg(test) for Web Vault parity tests.
)]

use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::{Context, Window};
pub use ibis_formats::vault_index::{ContentSearchHit, VaultBacklink as BacklinkHit};
use ibis_office_shell::editor::BaseEditor;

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
    graph: ibis_formats::vault_index::VaultGraphIndex,
    concept_kinds: std::collections::BTreeMap<String, String>,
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
            graph: ibis_formats::vault_index::VaultGraphIndex::default(),
            concept_kinds: std::collections::BTreeMap::new(),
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
            graph: ibis_formats::vault_index::VaultGraphIndex::default(),
            concept_kinds: std::collections::BTreeMap::new(),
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
        self.graph = ibis_formats::vault_index::VaultGraphIndex::default();
        self.all_tags_cache.clear();
        self.concept_kinds.clear();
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
        self.classification_taxonomy =
            ibis_formats::classification_taxonomy::ClassificationTaxonomy::resolve_from_in_memory_files(
                &file_pairs,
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
                if matches!(ext.as_str(), "xml" | "xlsx" | "xlsm" | "pdf")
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

        let mut md_entries: Vec<(
            String,
            Vec<String>,
            Vec<String>,
            Vec<ibis_formats::vault_index::RawLink>,
        )> = Vec::new();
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
                if let Ok(Some(metadata)) = ibis_formats::okf::concept(rel, content)
                    && let Some(kind) = metadata["type"].as_str()
                {
                    self.concept_kinds.insert(rel.clone(), kind.to_lowercase());
                }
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
                let (tags, aliases, links) =
                    ibis_formats::vault_index::extract_markdown_metadata(rel, content);
                md_entries.push((rel.clone(), tags, aliases, links));
            }
        }

        let is_obsidian_vault = self.files.iter().any(|p| {
            p == ".obsidian"
                || p.starts_with(".obsidian/")
                || p.ends_with("/.obsidian")
                || p.contains("/.obsidian/")
        });
        self.graph = ibis_formats::vault_index::VaultGraphIndex::build(
            &self.files,
            true,
            is_obsidian_vault,
            md_entries.iter().map(|(rel, tags, aliases, links)| {
                (
                    rel.as_str(),
                    tags.as_slice(),
                    aliases.as_slice(),
                    links.as_slice(),
                )
            }),
        );
        self.all_tags_cache = self.graph.all_tags(std::iter::empty());

        let mut object_metas: std::collections::BTreeMap<
            String,
            (u64, ibis_formats::vault_index::VaultObjectMeta),
        > = std::collections::BTreeMap::new();
        for (raw_rel, bytes) in &file_pairs {
            let rel = raw_rel.replace('\\', "/").trim_start_matches('/').to_owned();
            if rel.is_empty() {
                continue;
            }
            let meta = ibis_formats::vault_index::extract_object_meta_from_bytes(&rel, bytes);
            object_metas.insert(rel, (bytes.len() as u64, meta));
        }
        let snapshot = ibis_formats::vault_index::assemble_vault_ontology(
            object_metas.iter().map(|(rel, (size_bytes, meta))| {
                ibis_formats::vault_index::VaultObjectInput {
                    relative: rel,
                    size_bytes: *size_bytes,
                    modified_epoch: 0,
                    meta,
                }
            }),
            self.graph.all_tags_map(),
            &self.credentials,
            &self.extracted_sources,
        );
        self.base_objects = snapshot.objects;
        self.base_views = snapshot.views;
        self.merged_crosswalk = snapshot.crosswalk;
        self.ontology_actions = snapshot.actions;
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
        ibis_formats::vault_index::matches_vault_query(
            rel,
            query,
            self.concept_kinds.get(rel).map(String::as_str),
            self.graph.tags_for(rel),
        )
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
            let remaining = limit.saturating_sub(hits.len());
            if remaining == 0 {
                break;
            }
            hits.extend(ibis_formats::vault_index::search_text_lines(
                rel, content, &needle, remaining, 120,
            ));
        }
        hits
    }

    pub fn files_with_tag(&self, tag: &str) -> Vec<String> {
        self.graph
            .files_with_tag(&self.files, tag, &std::collections::BTreeMap::new())
    }

    pub fn tags_for(&self, rel: &str) -> Vec<String> {
        self.graph.tags_for(rel).to_vec()
    }

    pub fn all_tags(&self) -> Vec<(String, usize)> {
        self.all_tags_cache.clone()
    }

    pub fn backlinks_for(&self, rel: &str) -> Vec<BacklinkHit> {
        self.graph.backlinks_for(rel)
    }

    pub fn outgoing_links_for(&self, rel: &str) -> Vec<String> {
        self.graph.outgoing_links_for(rel)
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

    #[cfg(target_family = "wasm")]
    fn shows_path(&self, _path: &Path) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn web_vault_shares_desktop_tag_link_query_and_search_semantics() {
        let files = vec![
            "docs/spec.xlsx".to_owned(),
            "notes/alpha.md".to_owned(),
            "notes/beta.md".to_owned(),
            "sub/target.md".to_owned(),
        ];
        let mut contents = std::collections::BTreeMap::new();
        contents.insert(
            "notes/alpha.md".to_owned(),
            "\
---
type: Metric
tags: [Finance/Tax, Ops]
aliases: [アルファ, BudgetNote]
---
See [[TargetDoc]] and #Project/Web and [target](../sub/target.md).

```
#IgnoredInCodeBlock
```
"
            .to_owned(),
        );
        contents.insert(
            "notes/beta.md".to_owned(),
            "# Heading\n\nLinks to [[BudgetNote]] and [[target]].\n".to_owned(),
        );
        contents.insert(
            "sub/target.md".to_owned(),
            "# Target\n\nTarget note body.\n".to_owned(),
        );

        let folder = Folder::from_web_files(
            PathBuf::from("/web-vault"),
            "web-vault".to_owned(),
            files,
            contents,
        );

        // Frontmatter + inline tags (lowercased, code blocks excluded) and hierarchical tag queries.
        assert_eq!(
            folder.tags_for("notes/alpha.md"),
            vec!["finance/tax", "ops", "project/web"]
        );
        assert_eq!(folder.files_with_tag("FINANCE"), vec!["notes/alpha.md"]);
        assert_eq!(folder.files_with_tag("#project"), vec!["notes/alpha.md"]);

        // Wiki link alias + basename + relative markdown links match Desktop graph semantics.
        assert_eq!(
            folder.outgoing_links_for("notes/alpha.md"),
            vec!["sub/target.md"]
        );
        assert_eq!(
            folder.outgoing_links_for("notes/beta.md"),
            vec!["notes/alpha.md", "sub/target.md"]
        );
        assert_eq!(folder.backlinks_for("notes/alpha.md").len(), 1);
        assert_eq!(folder.backlinks_for("notes/alpha.md")[0].path, "notes/beta.md");
        assert_eq!(folder.backlinks_for("sub/target.md").len(), 2);

        // type:, tag:, and path substring queries match Desktop.
        assert!(folder.matches_query("notes/alpha.md", "type:metric"));
        assert!(folder.matches_query("notes/alpha.md", "tag:finance"));
        assert!(!folder.matches_query("notes/beta.md", "tag:finance"));
        assert!(folder.matches_query("docs/spec.xlsx", "spec.xl"));

        // Line search uses shared 1-based line + trimmed excerpt.
        let hits = folder.search_content("target note", 10);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].path, "sub/target.md");
        assert_eq!(hits[0].line, 3);
    }

    #[test]
    fn web_vault_indexes_sidecar_inline_tags_and_credentials_into_base_objects() {
        let mut contents = std::collections::BTreeMap::new();
        contents.insert(
            "notes/memo.md".to_owned(),
            "---\ntype: research-note\ntitle: Memo\nstatus: draft\n---\nBody with #inline-tag.\n"
                .to_owned(),
        );
        contents.insert(
            "docs/report.pdf.meta.md".to_owned(),
            "---\ntype: file-meta\ntarget: report.pdf\ntitle: Audited Report\nstatus: verified\ntags: [board]\n---\n"
                .to_owned(),
        );
        contents.insert(
            "certs/claim.sd-jwt".to_owned(),
            r#"eyJhbGciOiJFUzI1NiJ9.eyJpc3MiOiJkaWQ6ZXhhbXBsZToxMjMiLCJvcmciOiJTb3JhbmUifQ.sig~"#.to_owned(),
        );
        let mut binaries = std::collections::BTreeMap::new();
        binaries.insert(
            "docs/report.pdf".to_owned(),
            Arc::from(b"%PDF-1.4\n".as_slice()),
        );
        let files: Vec<String> = contents
            .keys()
            .chain(binaries.keys())
            .cloned()
            .collect();

        let folder = Folder::from_web_files_with_binaries(
            PathBuf::from("/web-vault"),
            "web-vault".to_owned(),
            files,
            contents,
            binaries,
        );

        let memo = folder
            .base_objects()
            .iter()
            .find(|o| o.path == "notes/memo.md")
            .unwrap();
        assert!(memo.tags.contains(&"inline-tag".to_owned()));

        let report = folder
            .base_objects()
            .iter()
            .find(|o| o.path == "docs/report.pdf")
            .unwrap();
        assert_eq!(report.title, "Audited Report");
        assert_eq!(
            report.resolve_value("status", None).map(|v| v.display_text()).as_deref(),
            Some("verified")
        );

        assert!(!folder.vault_credentials().is_empty());
        let cert = folder
            .base_objects()
            .iter()
            .find(|o| o.path == "certs/claim.sd-jwt")
            .unwrap();
        assert_eq!(
            cert.resolve_value("org", None).map(|v| v.display_text()).as_deref(),
            Some("Sorane")
        );

        let (updated, written_rel, _) = folder
            .with_updated_object_properties_persisted(
                "docs/report.pdf",
                &std::collections::BTreeMap::from([(
                    "topic".to_owned(),
                    Some(ibis_formats::base_view::PropertyValue::Text("Audit".to_owned())),
                )]),
                Some(&["board".to_owned(), "q4".to_owned()]),
            )
            .unwrap();
        assert_eq!(written_rel, "docs/report.pdf.meta.md");
        let report2 = updated
            .base_objects()
            .iter()
            .find(|o| o.path == "docs/report.pdf")
            .unwrap();
        assert_eq!(
            report2.resolve_value("topic", None).map(|v| v.display_text()).as_deref(),
            Some("Audit")
        );
    }
}

