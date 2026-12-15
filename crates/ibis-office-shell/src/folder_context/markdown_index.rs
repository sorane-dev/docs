// SPDX-License-Identifier: AGPL-3.0-only

use std::collections::BTreeMap;
use std::path::Path;
use std::time::SystemTime;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{Folder, FolderReference, ReferencePosition, extension, read_text, vault_db};

pub(super) use ibis_formats::vault_index::{
    RawLink, VaultGraphIndex, VaultObjectInput, VaultObjectMeta, assemble_vault_ontology, excerpt,
    extract_markdown_metadata, extract_object_meta_from_bytes,
};

const SEARCH_CACHE_BYTES: usize = 8 * 1024 * 1024;
const SEARCH_CACHE_FILES: usize = 256;
const METADATA_LIMIT: usize = super::SCAN_LIMIT;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Stamp {
    pub(super) size: u64,
    pub(super) modified: SystemTime,
}

impl Stamp {
    fn read(path: &Path) -> Option<Self> {
        let metadata = std::fs::File::open(path).ok()?.metadata().ok()?;
        Some(Self {
            size: metadata.len(),
            modified: metadata.modified().ok()?,
        })
    }
}

#[derive(Clone)]
struct Entry {
    stamp: Stamp,
    content: String,
    normalized: String,
    partial: bool,
}

use ibis_formats::base_view::{
    BaseObjectKind, BaseViewSpec, DEFAULT_ENTITY_KEYS, DataHealthReport, EntityCluster,
    OntologyActionSpec, PropertyCrosswalk, VaultObjectRecord,
    audit_vault_data_health_with_taxonomy, resolve_vault_entities,
};
use ibis_formats::binding_ir::{
    BindingSpec, VaultExtractedSource, extract_vault_source_bytes, is_vault_binding_spec_path,
    load_vault_binding_spec,
};
use ibis_formats::classification_taxonomy::ClassificationTaxonomy;
use ibis_formats::form_assist::{
    FormMapping, PresentationRequestNote, VaultCredentialSummary, VaultProfile,
    parse_credential_bytes, parse_form_mapping_markdown, parse_presentation_request_markdown,
    parse_profile_markdown,
};

fn default_stamp() -> Stamp {
    Stamp {
        size: 0,
        modified: std::time::UNIX_EPOCH,
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct CachedObjectMeta {
    #[serde(skip, default = "default_stamp")]
    pub(super) stamp: Stamp,
    #[serde(flatten)]
    pub(super) meta: VaultObjectMeta,
}

#[derive(Clone, Debug)]
pub(super) struct CachedFile {
    pub(super) stamp: Stamp,
    pub(super) partial: bool,
    pub(super) tags: Vec<String>,
    pub(super) aliases: Vec<String>,
    pub(super) links: Vec<RawLink>,
    pub(super) profile: Option<VaultProfile>,
    pub(super) form_mapping: Option<FormMapping>,
    pub(super) presentation_request: Option<PresentationRequestNote>,
}

#[derive(Clone, Debug)]
pub(super) struct CachedCredential {
    pub(super) stamp: Stamp,
    pub(super) summary: Option<VaultCredentialSummary>,
}

#[derive(Clone, Debug)]
pub(super) struct Backlink {
    pub(super) source: FolderReference,
    pub(super) line: usize,
    pub(super) excerpt: String,
}

#[derive(Clone, Default)]
pub(super) struct MarkdownIndex {
    entries: BTreeMap<String, Entry>,
    graph: VaultGraphIndex,
    backlinks: BTreeMap<String, Vec<Backlink>>,
    profiles: Vec<VaultProfile>,
    form_mappings: Vec<FormMapping>,
    presentation_requests: Vec<PresentationRequestNote>,
    credentials: Vec<VaultCredentialSummary>,
    binding_specs: Vec<BindingSpec>,
    extracted_sources: Vec<VaultExtractedSource>,
    base_objects: Vec<VaultObjectRecord>,
    base_views: Vec<BaseViewSpec>,
    merged_crosswalk: Option<PropertyCrosswalk>,
    ontology_actions: Vec<OntologyActionSpec>,
    entity_clusters: Vec<EntityCluster>,
    data_health: DataHealthReport,
    classification_taxonomy: ClassificationTaxonomy,
    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) partial: bool,
    #[cfg(test)]
    pub(super) cache_hits: usize,
}

impl MarkdownIndex {
    pub(super) fn build(folder: &Folder) -> Self {
        let mut cached = vault_db::load_all(&folder.root).unwrap_or_default();
        let mut remaining_search_bytes = SEARCH_CACHE_BYTES;
        let mut search_files = 0usize;
        let mut entries = BTreeMap::new();
        let mut current_files = BTreeMap::<String, CachedFile>::new();
        let mut updated_paths = Vec::<String>::new();
        let mut incomplete = false;
        #[cfg(test)]
        let mut cache_hits = 0usize;

        let mut markdown = folder
            .files
            .iter()
            .filter(|path| matches!(extension(Path::new(path)).as_str(), "md" | "markdown"));

        for relative in markdown.by_ref().take(METADATA_LIMIT) {
            let Ok(path) = folder.resolve(relative) else {
                incomplete = true;
                continue;
            };
            let Some(stamp) = Stamp::read(&path) else {
                incomplete = true;
                continue;
            };

            let maybe_cached = cached.remove(relative).filter(|entry| entry.stamp == stamp);
            if let Some(entry) = maybe_cached {
                #[cfg(test)]
                {
                    cache_hits += 1;
                }
                incomplete |= entry.partial;
                if search_files < SEARCH_CACHE_FILES && remaining_search_bytes > 0 {
                    if let Ok((content, partial)) = read_text(&path)
                        && Stamp::read(&path) == Some(stamp)
                    {
                        let normalized = content.to_lowercase();
                        if let Some(budget) =
                            remaining_search_bytes.checked_sub(content.len() + normalized.len())
                        {
                            remaining_search_bytes = budget;
                            search_files += 1;
                            entries.insert(
                                relative.clone(),
                                Entry {
                                    stamp,
                                    content,
                                    normalized,
                                    partial,
                                },
                            );
                        }
                    }
                }
                current_files.insert(relative.clone(), entry);
                continue;
            }

            let Ok((content, partial)) = read_text(&path) else {
                incomplete = true;
                continue;
            };
            if Stamp::read(&path) != Some(stamp) {
                incomplete = true;
                continue;
            }
            incomplete |= partial;

            let (tags, aliases, links) = extract_markdown_metadata(relative, &content);
            let profile = parse_profile_markdown(relative, &content);
            let form_mapping = parse_form_mapping_markdown(relative, &content);
            let presentation_request = parse_presentation_request_markdown(relative, &content);
            current_files.insert(
                relative.clone(),
                CachedFile {
                    stamp,
                    partial,
                    tags,
                    aliases,
                    links,
                    profile,
                    form_mapping,
                    presentation_request,
                },
            );
            updated_paths.push(relative.clone());

            if search_files < SEARCH_CACHE_FILES && remaining_search_bytes > 0 {
                let normalized = content.to_lowercase();
                if let Some(budget) =
                    remaining_search_bytes.checked_sub(content.len() + normalized.len())
                {
                    remaining_search_bytes = budget;
                    search_files += 1;
                    entries.insert(
                        relative.clone(),
                        Entry {
                            stamp,
                            content,
                            normalized,
                            partial,
                        },
                    );
                }
            }
        }

        let removed: Vec<String> = cached.into_keys().collect();
        let updated: Vec<(String, &CachedFile)> = updated_paths
            .iter()
            .filter_map(|path| current_files.get(path).map(|entry| (path.clone(), entry)))
            .collect();
        if let Err(err) = vault_db::sync_diff(&folder.root, &removed, &updated) {
            log::warn!("Failed to persist vault index cache: {err}");
        }

        // Incrementally index `.sd-jwt` and `.mdoc` credentials inside the Vault.
        let mut cached_creds = vault_db::load_credentials(&folder.root).unwrap_or_default();
        let mut current_creds = BTreeMap::<String, CachedCredential>::new();
        let mut updated_cred_paths = Vec::<String>::new();
        for relative in folder
            .files
            .iter()
            .filter(|path| matches!(extension(Path::new(path)).as_str(), "sd-jwt" | "mdoc"))
            .take(512)
        {
            let Ok(path) = folder.resolve(relative) else {
                continue;
            };
            let Some(stamp) = Stamp::read(&path) else {
                continue;
            };
            if let Some(entry) = cached_creds
                .remove(relative)
                .filter(|entry| entry.stamp == stamp)
            {
                current_creds.insert(relative.clone(), entry);
                continue;
            }
            let summary = if stamp.size <= 1024 * 1024 {
                std::fs::read(&path)
                    .ok()
                    .and_then(|bytes| parse_credential_bytes(relative, &extension(&path), &bytes))
            } else {
                None
            };
            current_creds.insert(relative.clone(), CachedCredential { stamp, summary });
            updated_cred_paths.push(relative.clone());
        }
        let removed_creds: Vec<String> = cached_creds.into_keys().collect();
        let updated_creds: Vec<(String, &CachedCredential)> = updated_cred_paths
            .iter()
            .filter_map(|path| current_creds.get(path).map(|entry| (path.clone(), entry)))
            .collect();
        if let Err(err) =
            vault_db::sync_credentials_diff(&folder.root, &removed_creds, &updated_creds)
        {
            log::warn!("Failed to persist vault credentials cache: {err}");
        }

        let mut profiles = Vec::new();
        let mut form_mappings = Vec::new();
        let mut presentation_requests = Vec::new();
        for entry in current_files.values() {
            if let Some(profile) = &entry.profile {
                profiles.push(profile.clone());
            }
            if let Some(mapping) = &entry.form_mapping {
                form_mappings.push(mapping.clone());
            }
            if let Some(req) = &entry.presentation_request {
                presentation_requests.push(req.clone());
            }
        }
        let credentials: Vec<VaultCredentialSummary> = current_creds
            .into_values()
            .filter_map(|entry| entry.summary)
            .collect();

        let graph = VaultGraphIndex::build(
            &folder.files,
            !folder.truncated && folder.skipped == 0,
            folder.is_obsidian_vault,
            current_files.iter().map(|(path, entry)| {
                (
                    path.as_str(),
                    entry.tags.as_slice(),
                    entry.aliases.as_slice(),
                    entry.links.as_slice(),
                )
            }),
        );
        let mut backlinks = BTreeMap::<String, Vec<Backlink>>::new();
        for (target, links) in graph.backlinks_map() {
            let mapped = links
                .iter()
                .map(|b| Backlink {
                    source: FolderReference {
                        path: b.source_path.clone(),
                        position: b
                            .heading
                            .as_ref()
                            .map(|title| ReferencePosition::Heading(title.clone())),
                    },
                    line: b.line,
                    excerpt: b.excerpt.clone(),
                })
                .collect();
            backlinks.insert(target.clone(), mapped);
        }

        // Phase 3: index Vault Binding Specs (`*.binding.json`, `*.view.json`, `*mapping.json`)
        // and extract structured sources from matching `.xml`, `.xlsx`, and `.pdf` files.
        let mut indexed_spec_pairs: Vec<(String, BindingSpec)> = Vec::new();
        for relative in folder
            .files
            .iter()
            .filter(|path| is_vault_binding_spec_path(path))
            .take(128)
        {
            let Ok(path) = folder.resolve(relative) else {
                continue;
            };
            let Some(stamp) = Stamp::read(&path) else {
                continue;
            };
            if stamp.size > 1024 * 1024 {
                continue;
            }
            if let Ok(bytes) = std::fs::read(&path)
                && let Some(spec) = load_vault_binding_spec(relative, &bytes)
            {
                indexed_spec_pairs.push((relative.clone(), spec));
            }
        }
        let mut extracted_sources = Vec::new();
        if !indexed_spec_pairs.is_empty() {
            for relative in folder
                .files
                .iter()
                .filter(|path| {
                    matches!(
                        extension(Path::new(path)).as_str(),
                        "xml" | "xlsx" | "xlsm" | "pdf"
                    )
                })
                .take(256)
            {
                let Ok(path) = folder.resolve(relative) else {
                    continue;
                };
                let Some(stamp) = Stamp::read(&path) else {
                    continue;
                };
                if stamp.size == 0 || stamp.size > 2 * 1024 * 1024 {
                    continue;
                }
                if let Ok(bytes) = std::fs::read(&path)
                    && let Some(src) = extract_vault_source_bytes(
                        relative,
                        &extension(&path),
                        &bytes,
                        &indexed_spec_pairs,
                    )
                {
                    extracted_sources.push(src);
                }
            }
        }
        let binding_specs: Vec<BindingSpec> =
            indexed_spec_pairs.into_iter().map(|(_, s)| s).collect();

        // Phase 1A (Live Base View): incrementally cache lightweight metadata across
        // Markdown, PDF, OOXML (XLSX/DOCX/PPTX), CSV/TSV, Obsidian .base, and sidecars.
        let mut cached_objects = vault_db::load_object_meta(&folder.root).unwrap_or_default();
        let mut current_objects = BTreeMap::<String, CachedObjectMeta>::new();
        let mut updated_object_paths = Vec::<String>::new();
        for relative in folder.files.iter().take(METADATA_LIMIT) {
            let Ok(path) = folder.resolve(relative) else {
                continue;
            };
            let Some(stamp) = Stamp::read(&path) else {
                continue;
            };
            if let Some(meta) = cached_objects
                .remove(relative)
                .filter(|entry| entry.stamp == stamp)
            {
                current_objects.insert(relative.clone(), meta);
                continue;
            }
            let meta = extract_object_meta(relative, &path, stamp);
            current_objects.insert(relative.clone(), meta);
            updated_object_paths.push(relative.clone());
        }
        let removed_objects: Vec<String> = cached_objects.into_keys().collect();
        let updated_objects: Vec<(String, &CachedObjectMeta)> = updated_object_paths
            .iter()
            .filter_map(|p| current_objects.get(p).map(|m| (p.clone(), m)))
            .collect();
        if let Err(err) =
            vault_db::sync_object_meta_diff(&folder.root, &removed_objects, &updated_objects)
        {
            log::warn!("Failed to persist vault objects cache: {err}");
        }

        let object_inputs: Vec<VaultObjectInput<'_>> = current_objects
            .iter()
            .map(|(relative, entry)| VaultObjectInput {
                relative,
                size_bytes: entry.stamp.size,
                modified_epoch: entry
                    .stamp
                    .modified
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0),
                meta: &entry.meta,
            })
            .collect();
        let snapshot = assemble_vault_ontology(
            object_inputs,
            graph.all_tags_map(),
            &credentials,
            &extracted_sources,
        );
        let base_objects = snapshot.objects;
        let base_views = snapshot.views;
        let merged_crosswalk = snapshot.crosswalk;
        let ontology_actions = snapshot.actions;
        if let Err(err) = vault_db::sync_base_sql_tables(
            &folder.root,
            &base_objects,
            merged_crosswalk.as_ref(),
        ) {
            log::warn!("Failed to sync vault base SQL tables: {err}");
        }
        let classification_taxonomy =
            ClassificationTaxonomy::resolve_for_dir(Some(&folder.root), None);
        let entity_clusters = resolve_vault_entities(
            &base_objects,
            merged_crosswalk.as_ref(),
            DEFAULT_ENTITY_KEYS,
        );
        let now_epoch = SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let data_health = audit_vault_data_health_with_taxonomy(
            &base_objects,
            merged_crosswalk.as_ref(),
            now_epoch,
            90,
            Some(&classification_taxonomy),
        );

        Self {
            entries,
            graph,
            backlinks,
            profiles,
            form_mappings,
            presentation_requests,
            credentials,
            binding_specs,
            extracted_sources,
            base_objects,
            base_views,
            merged_crosswalk,
            ontology_actions,
            entity_clusters,
            data_health,
            classification_taxonomy,
            partial: incomplete
                || markdown.next().is_some()
                || folder.truncated
                || folder.skipped > 0,
            #[cfg(test)]
            cache_hits,
        }
    }

    pub(super) fn graph(&self) -> &VaultGraphIndex {
        &self.graph
    }

    pub(super) fn backlinks(&self, relative: &str) -> &[Backlink] {
        self.backlinks
            .get(relative)
            .map(Vec::as_slice)
            .unwrap_or_default()
    }

    pub(super) fn outgoing_links(&self, relative: &str) -> Vec<String> {
        self.graph.outgoing_links_for(relative)
    }

    pub(super) fn tags(&self, relative: &str) -> &[String] {
        self.graph.tags_for(relative)
    }

    pub(super) fn aliases(&self) -> &BTreeMap<String, Vec<String>> {
        self.graph.aliases()
    }

    pub(super) fn profiles(&self) -> &[VaultProfile] {
        &self.profiles
    }

    pub(super) fn form_mappings(&self) -> &[FormMapping] {
        &self.form_mappings
    }

    pub(super) fn presentation_requests(&self) -> &[PresentationRequestNote] {
        &self.presentation_requests
    }

    pub(super) fn credentials(&self) -> &[VaultCredentialSummary] {
        &self.credentials
    }

    pub(super) fn binding_specs(&self) -> &[BindingSpec] {
        &self.binding_specs
    }

    pub(super) fn extracted_sources(&self) -> &[VaultExtractedSource] {
        &self.extracted_sources
    }

    pub(super) fn base_objects(&self) -> &[VaultObjectRecord] {
        &self.base_objects
    }

    pub(super) fn base_views(&self) -> &[BaseViewSpec] {
        &self.base_views
    }

    pub(super) fn merged_crosswalk(&self) -> Option<&PropertyCrosswalk> {
        self.merged_crosswalk.as_ref()
    }

    pub(super) fn ontology_actions(&self) -> &[OntologyActionSpec] {
        &self.ontology_actions
    }

    pub(super) fn entity_clusters(&self) -> &[EntityCluster] {
        &self.entity_clusters
    }

    pub(super) fn data_health(&self) -> &DataHealthReport {
        &self.data_health
    }

    pub(super) fn classification_taxonomy(&self) -> &ClassificationTaxonomy {
        &self.classification_taxonomy
    }

    pub(super) fn search(
        &self,
        relative: &str,
        path: &Path,
        query: &str,
    ) -> Option<(Vec<Value>, bool)> {
        let entry = self.entries.get(relative)?;
        if Stamp::read(path) != Some(entry.stamp) {
            return None;
        }
        let matches = entry
            .content
            .lines()
            .zip(entry.normalized.lines())
            .enumerate()
            .filter(|(_, (_, normalized))| normalized.contains(query))
            .take(3)
            .map(|(index, (line, _))| json!({"line":index + 1,"text":excerpt(line, 150)}))
            .collect();
        Some((matches, entry.partial))
    }
}

fn read_prefix_bytes(path: &Path, limit: usize) -> Option<Vec<u8>> {
    use std::io::Read as _;
    let file = std::fs::File::open(path).ok()?;
    let mut buf = Vec::with_capacity(limit.min(64 * 1024));
    file.take(limit as u64).read_to_end(&mut buf).ok()?;
    Some(buf)
}

fn extract_object_meta(relative: &str, path: &Path, stamp: Stamp) -> CachedObjectMeta {
    let ext = extension(path);
    let kind = BaseObjectKind::from_path(relative);
    let meta = if matches!(ext.as_str(), "md" | "markdown" | "base") {
        read_text(path)
            .map(|(content, _)| extract_object_meta_from_bytes(relative, content.as_bytes()))
            .unwrap_or_default()
    } else {
        match kind {
            BaseObjectKind::Pdf if stamp.size > 0 && stamp.size <= 16 * 1024 * 1024 => {
                std::fs::read(path)
                    .map(|bytes| extract_object_meta_from_bytes(relative, &bytes))
                    .unwrap_or_default()
            }
            BaseObjectKind::Xlsx | BaseObjectKind::Docx | BaseObjectKind::Pptx
                if stamp.size > 0
                    && stamp.size <= 32 * 1024 * 1024
                    && matches!(ext.as_str(), "xlsx" | "xlsm" | "docx" | "pptx") =>
            {
                std::fs::read(path)
                    .map(|bytes| extract_object_meta_from_bytes(relative, &bytes))
                    .unwrap_or_default()
            }
            BaseObjectKind::Csv if stamp.size > 0 => read_prefix_bytes(path, 64 * 1024)
                .map(|prefix| extract_object_meta_from_bytes(relative, &prefix))
                .unwrap_or_default(),
            _ => VaultObjectMeta::default(),
        }
    };
    CachedObjectMeta { stamp, meta }
}

