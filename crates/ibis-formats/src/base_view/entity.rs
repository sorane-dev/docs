// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use std::collections::{BTreeMap, BTreeSet};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use super::*;

// ---------------------------------------------------------------------------
// Phase 1C: Related context links across multi-format Vault objects
// ---------------------------------------------------------------------------

/// A contextually related Vault file surfaced in the Right Dock for any document kind.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelatedObjectHit {
    pub path: String,
    pub title: String,
    pub kind: BaseObjectKind,
    pub score: u32,
    pub reasons: Vec<String>,
}

/// Find Vault objects related to `target` via shared topic (crosswalk-aware), shared tags,
/// shared organization/author, same folder, or normalized title/keyword overlap.
pub fn find_related_objects(
    target: &VaultObjectRecord,
    all: &[VaultObjectRecord],
    crosswalk: Option<&PropertyCrosswalk>,
    limit: usize,
) -> Vec<RelatedObjectHit> {
    if limit == 0 {
        return Vec::new();
    }
    let target_topic = target
        .resolve_value("topic", crosswalk)
        .map(|v| normalize_token(&v.display_text()));
    let target_org = target
        .resolve_value("organization", crosswalk)
        .map(|v| normalize_token(&v.display_text()));
    let target_tags: BTreeSet<String> = target
        .tags
        .iter()
        .map(|t| normalize_token(t))
        .filter(|t| !t.is_empty())
        .collect();
    let target_folder = target.path.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
    let target_tokens = extract_significant_tokens(&target.title);

    let mut hits = Vec::new();
    for cand in all {
        if cand.path == target.path || is_sidecar_meta_path(&cand.path) {
            continue;
        }
        let mut score = 0u32;
        let mut reasons = Vec::new();

        if let (Some(tt), Some(ct_val)) = (
            target_topic.as_deref(),
            cand.resolve_value("topic", crosswalk),
        ) {
            let ct = normalize_token(&ct_val.display_text());
            if !tt.is_empty() && tt == ct {
                score += 40;
                reasons.push(format!("トピック一致: {}", ct_val.display_text()));
            }
        }

        if let (Some(to), Some(co_val)) = (
            target_org.as_deref(),
            cand.resolve_value("organization", crosswalk),
        ) {
            let co = normalize_token(&co_val.display_text());
            if !to.is_empty() && to == co {
                score += 45;
                reasons.push(format!("組織一致: {}", co_val.display_text()));
            }
        }

        let shared_tags: Vec<&String> = cand
            .tags
            .iter()
            .filter(|t| target_tags.contains(&normalize_token(t)))
            .collect();
        if !shared_tags.is_empty() {
            score += (shared_tags.len().min(3) as u32) * 20;
            let preview = shared_tags
                .iter()
                .take(2)
                .map(|t| format!("#{t}"))
                .collect::<Vec<_>>()
                .join(" ");
            reasons.push(format!("共通タグ: {preview}"));
        }

        let cand_tokens = extract_significant_tokens(&cand.title);
        let shared_words: Vec<&String> = target_tokens
            .iter()
            .filter(|w| cand_tokens.contains(*w))
            .collect();
        if !shared_words.is_empty() {
            score += (shared_words.len().min(3) as u32) * 15;
            reasons.push(format!("関連語: {}", shared_words[0]));
        }

        let cand_folder = cand.path.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
        if !target_folder.is_empty() && target_folder == cand_folder && score > 0 {
            score += 5;
        } else if !target_folder.is_empty() && target_folder == cand_folder {
            score += 8;
            reasons.push(format!("同フォルダ: {target_folder}"));
        }

        if score > 0 {
            hits.push(RelatedObjectHit {
                path: cand.path.clone(),
                title: cand.title.clone(),
                kind: cand.kind,
                score,
                reasons,
            });
        }
    }

    hits.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.path.cmp(&b.path)));
    hits.truncate(limit);
    hits
}

pub(super) fn normalize_token(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        let mapped = match ch {
            '\u{FF01}'..='\u{FF5E}' => char::from_u32(ch as u32 - 0xFEE0).unwrap_or(ch),
            '\u{3000}' => ' ',
            other => other,
        };
        for lower in mapped.to_lowercase() {
            if !lower.is_whitespace() && !matches!(lower, '-' | '_' | '・' | '/' | '\\') {
                out.push(lower);
            }
        }
    }
    out.replace("株式会社", "")
        .replace("(株)", "")
        .replace("㈱", "")
}

pub(super) fn extract_significant_tokens(title: &str) -> BTreeSet<String> {
    title
        .split(|c: char| !c.is_alphanumeric())
        .map(normalize_token)
        .filter(|w| w.chars().count() >= 3)
        .collect()
}

// ---------------------------------------------------------------------------
// Phase 2: Cross-Vault Entity Resolution, Golden Record & Data Health Audit
// ---------------------------------------------------------------------------

/// One occurrence of an entity value inside a Vault object.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EntityMention {
    pub path: String,
    pub title: String,
    pub kind: BaseObjectKind,
    pub property_key: String,
    pub raw_value: String,
    pub source: PropertySourceLayer,
}

/// Resolved entity cluster grouping equivalent surface forms (e.g., `株式会社ソラネ` / `㈱ソラネ`)
/// across multiple files and formats in a Vault.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EntityCluster {
    pub canonical_id: String,
    pub property_key: String,
    pub canonical_label: String,
    pub variants: Vec<String>,
    pub has_variants: bool,
    pub mentions: Vec<EntityMention>,
}

/// Default property keys inspected by cross-Vault Entity Resolution.
pub const DEFAULT_ENTITY_KEYS: &[&str] = &["organization", "author", "topic"];

/// Cluster entities across `objects` by normalized surface form (full/half-width,
/// whitespace, punctuation, and Japanese corporate designators such as `株式会社` / `㈱` / `(株)`).
pub fn resolve_vault_entities(
    objects: &[VaultObjectRecord],
    crosswalk: Option<&PropertyCrosswalk>,
    property_keys: &[&str],
) -> Vec<EntityCluster> {
    let keys: &[&str] = if property_keys.is_empty() {
        DEFAULT_ENTITY_KEYS
    } else {
        property_keys
    };

    // Map: (canonical_prop_key, normalized_entity_token) -> mentions
    let mut grouped: BTreeMap<(String, String), Vec<EntityMention>> = BTreeMap::new();
    for obj in objects {
        if is_sidecar_meta_path(&obj.path) {
            continue;
        }
        for &raw_prop in keys {
            let prop_key = crosswalk
                .map(|cw| cw.canonical_key_for(raw_prop))
                .unwrap_or_else(|| normalize_key(raw_prop));
            let Some(val) = obj.resolve_value(&prop_key, crosswalk) else {
                continue;
            };
            let source_layer = obj
                .properties
                .get(&prop_key)
                .map(|p| p.source)
                .unwrap_or(PropertySourceLayer::FileMeta);
            let raw_items: Vec<String> = match val {
                PropertyValue::List(items) => items,
                other => vec![other.display_text()],
            };
            for item in raw_items {
                let trimmed = item.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let norm = normalize_token(trimmed);
                if norm.is_empty() {
                    continue;
                }
                grouped
                    .entry((prop_key.clone(), norm))
                    .or_default()
                    .push(EntityMention {
                        path: obj.path.clone(),
                        title: obj.title.clone(),
                        kind: obj.kind,
                        property_key: prop_key.clone(),
                        raw_value: trimmed.to_owned(),
                        source: source_layer,
                    });
            }
        }
    }

    let mut clusters = Vec::new();
    for ((prop_key, norm), mentions) in grouped {
        let mut variant_counts: BTreeMap<String, (usize, PropertySourceLayer)> = BTreeMap::new();
        for m in &mentions {
            let entry = variant_counts
                .entry(m.raw_value.clone())
                .or_insert((0, m.source));
            entry.0 += 1;
            if m.source < entry.1 {
                entry.1 = m.source;
            }
        }
        let variants: Vec<String> = variant_counts.keys().cloned().collect();
        let has_variants = variants.len() > 1;
        // Pick canonical label by highest trust layer, then highest frequency, then longest surface form.
        let canonical_label = variant_counts
            .into_iter()
            .min_by(|(la, (ca, sa)), (lb, (cb, sb))| {
                sa.cmp(sb)
                    .then_with(|| cb.cmp(ca))
                    .then_with(|| lb.chars().count().cmp(&la.chars().count()))
                    .then_with(|| la.cmp(lb))
            })
            .map(|(label, _)| label)
            .unwrap_or_else(|| norm.clone());

        clusters.push(EntityCluster {
            canonical_id: format!("{prop_key}:{norm}"),
            property_key: prop_key,
            canonical_label,
            variants,
            has_variants,
            mentions,
        });
    }

    clusters.sort_by(|a, b| {
        b.has_variants
            .cmp(&a.has_variants)
            .then_with(|| b.mentions.len().cmp(&a.mentions.len()))
            .then_with(|| a.canonical_id.cmp(&b.canonical_id))
    });
    clusters
}

/// Winning attribute value for a synthesized Golden Entity Record.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GoldenEntityProperty {
    pub key: String,
    pub value: String,
    pub source_path: String,
    pub source_layer: PropertySourceLayer,
}

/// Disagreement between two files claiming different values for the same entity attribute.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EntityPropertyConflict {
    pub key: String,
    pub values: Vec<(String, String, PropertySourceLayer)>,
}

/// Synthesized Golden Record for a resolved [`EntityCluster`], combining properties across
/// all mentioning files with trust-layer precedence and surfacing conflicts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GoldenEntityRecord {
    pub canonical_id: String,
    pub canonical_label: String,
    pub property_key: String,
    pub mention_count: usize,
    pub variants: Vec<String>,
    pub attributes: Vec<GoldenEntityProperty>,
    pub conflicts: Vec<EntityPropertyConflict>,
}

/// Synthesize a [`GoldenEntityRecord`] from an [`EntityCluster`] and the full Vault object list.
pub fn synthesize_entity_record(
    cluster: &EntityCluster,
    objects: &[VaultObjectRecord],
    crosswalk: Option<&PropertyCrosswalk>,
) -> GoldenEntityRecord {
    let mention_paths: BTreeSet<&str> = cluster.mentions.iter().map(|m| m.path.as_str()).collect();
    let mut candidates: BTreeMap<String, Vec<(String, String, PropertySourceLayer, u64)>> =
        BTreeMap::new();

    let skip: BTreeSet<&str> = [
        "title",
        "path",
        "page_count",
        "row_count_est",
        "sheet_count",
        "column_count",
        "columns",
        "sheets",
    ]
    .into_iter()
    .collect();

    for obj in objects {
        if !mention_paths.contains(obj.path.as_str()) {
            continue;
        }
        for (raw_key, prop) in &obj.properties {
            let key = crosswalk
                .map(|cw| cw.canonical_key_for(raw_key))
                .unwrap_or_else(|| raw_key.clone());
            if skip.contains(key.as_str()) || key == cluster.property_key {
                continue;
            }
            let display = prop.value.display_text();
            if display.trim().is_empty() {
                continue;
            }
            candidates.entry(key).or_default().push((
                display,
                obj.path.clone(),
                prop.source,
                obj.modified_epoch,
            ));
        }
    }

    let mut attributes = Vec::new();
    let mut conflicts = Vec::new();
    for (key, mut entries) in candidates {
        // Order by trust layer (lower = higher trust), then newest modified_epoch, then path.
        entries.sort_by(|a, b| {
            a.2.cmp(&b.2)
                .then_with(|| b.3.cmp(&a.3))
                .then_with(|| a.1.cmp(&b.1))
        });
        if let Some(winner) = entries.first() {
            attributes.push(GoldenEntityProperty {
                key: key.clone(),
                value: winner.0.clone(),
                source_path: winner.1.clone(),
                source_layer: winner.2,
            });
        }
        let unique_norm: BTreeSet<String> =
            entries.iter().map(|e| normalize_token(&e.0)).collect();
        if unique_norm.len() > 1 {
            conflicts.push(EntityPropertyConflict {
                key,
                values: entries
                    .into_iter()
                    .map(|(v, p, s, _)| (v, p, s))
                    .collect(),
            });
        }
    }

    GoldenEntityRecord {
        canonical_id: cluster.canonical_id.clone(),
        canonical_label: cluster.canonical_label.clone(),
        property_key: cluster.property_key.clone(),
        mention_count: cluster.mentions.len(),
        variants: cluster.variants.clone(),
        attributes,
        conflicts,
    }
}

/// Severity of a Vault Data Health finding.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DataHealthSeverity {
    Warning,
    Info,
}

/// Category of a Vault Data Health finding.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DataHealthIssueKind {
    SchemaDrift,
    EntityVariant,
    StaleDocument,
    OrphanSidecar,
    UnclassifiedSensitive,
}

/// One actionable finding from [`audit_vault_data_health`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DataHealthIssue {
    pub kind: DataHealthIssueKind,
    pub severity: DataHealthSeverity,
    pub path: Option<String>,
    pub summary: String,
    pub suggestion: String,
    #[serde(default)]
    pub alias_key: Option<String>,
    #[serde(default)]
    pub canonical_key: Option<String>,
    #[serde(default)]
    pub entity_canonical_id: Option<String>,
    #[serde(default)]
    pub entity_canonical_label: Option<String>,
}

/// Aggregated Data Health & Schema Drift audit report for a Vault.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DataHealthReport {
    pub total_objects: usize,
    pub issue_count: usize,
    pub drift_count: usize,
    pub variant_count: usize,
    pub stale_count: usize,
    pub orphan_sidecar_count: usize,
    #[serde(default)]
    pub unclassified_sensitive_count: usize,
    pub issues: Vec<DataHealthIssue>,
}

/// Audit a Vault's objects for schema drift, entity surface-form variants, stale active
/// documents, and orphan sidecar notes.
pub fn audit_vault_data_health(
    objects: &[VaultObjectRecord],
    crosswalk: Option<&PropertyCrosswalk>,
    now_epoch: u64,
    stale_days: u64,
) -> DataHealthReport {
    audit_vault_data_health_with_taxonomy(objects, crosswalk, now_epoch, stale_days, None)
}

/// Audit a Vault's data health using an optional workspace
/// [`crate::classification_taxonomy::ClassificationTaxonomy`].
pub fn audit_vault_data_health_with_taxonomy(
    objects: &[VaultObjectRecord],
    crosswalk: Option<&PropertyCrosswalk>,
    now_epoch: u64,
    stale_days: u64,
    taxonomy: Option<&crate::classification_taxonomy::ClassificationTaxonomy>,
) -> DataHealthReport {
    let mut issues = Vec::new();
    let mut drift_count = 0usize;
    let mut variant_count = 0usize;
    let mut stale_count = 0usize;
    let mut orphan_sidecar_count = 0usize;

    // 1. Schema drift: unmerged synonym keys
    for cand in suggest_property_merges(objects, crosswalk) {
        drift_count += 1;
        issues.push(DataHealthIssue {
            kind: DataHealthIssueKind::SchemaDrift,
            severity: DataHealthSeverity::Warning,
            path: None,
            summary: format!(
                "未統合プロパティ `{}`（{} 件）— `{}` と同義の可能性があります",
                cand.alias_key, cand.affected_count, cand.canonical_key
            ),
            suggestion: format!("Crosswalk で `{}` → `{}` へ統合", cand.alias_key, cand.canonical_key),
            alias_key: Some(cand.alias_key),
            canonical_key: Some(cand.canonical_key),
            entity_canonical_id: None,
            entity_canonical_label: None,
        });
    }

    // 2. Entity surface-form variants
    for cluster in resolve_vault_entities(objects, crosswalk, DEFAULT_ENTITY_KEYS) {
        if cluster.has_variants {
            variant_count += 1;
            let sample_path = cluster.mentions.first().map(|m| m.path.clone());
            issues.push(DataHealthIssue {
                kind: DataHealthIssueKind::EntityVariant,
                severity: DataHealthSeverity::Warning,
                path: sample_path,
                summary: format!(
                    "表記ゆれ（{}）: {} → 推奨「{}」（{} 件）",
                    cluster.property_key,
                    cluster.variants.join(" / "),
                    cluster.canonical_label,
                    cluster.mentions.len()
                ),
                suggestion: format!("表記を「{}」へ統一", cluster.canonical_label),
                alias_key: None,
                canonical_key: Some(cluster.property_key.clone()),
                entity_canonical_id: Some(cluster.canonical_id),
                entity_canonical_label: Some(cluster.canonical_label),
            });
        }
    }

    // 3. Stale active documents (in-progress status untouched for >= stale_days)
    let stale_secs = stale_days.saturating_mul(86_400);
    let non_sidecar_paths: BTreeSet<&str> = objects
        .iter()
        .filter(|o| !is_sidecar_meta_path(&o.path))
        .map(|o| o.path.as_str())
        .collect();

    for obj in objects {
        if is_sidecar_meta_path(&obj.path) {
            if let Some(target) = obj.path.strip_suffix(".meta.md") {
                if !non_sidecar_paths.contains(target) {
                    orphan_sidecar_count += 1;
                    issues.push(DataHealthIssue {
                        kind: DataHealthIssueKind::OrphanSidecar,
                        severity: DataHealthSeverity::Info,
                        path: Some(obj.path.clone()),
                        summary: format!("孤立サイドカー: {}（対象 {} が見つかりません）", obj.path, target),
                        suggestion: "対象ファイルの移動先に追従するか、不要なら削除してください".to_owned(),
                        alias_key: None,
                        canonical_key: None,
                        entity_canonical_id: None,
                        entity_canonical_label: None,
                    });
                }
            }
            continue;
        }

        if now_epoch > 0 && stale_secs > 0 && obj.modified_epoch > 0 {
            let age = now_epoch.saturating_sub(obj.modified_epoch);
            let is_wip = obj
                .resolve_value("status", crosswalk)
                .map(|v| v.display_text().to_lowercase())
                .is_some_and(|s| {
                    matches!(
                        s.as_str(),
                        "未読" | "精読中" | "対応中" | "確認中" | "draft" | "wip" | "in_progress" | "todo"
                    )
                });
            if is_wip && age >= stale_secs {
                let days = age / 86_400;
                stale_count += 1;
                issues.push(DataHealthIssue {
                    kind: DataHealthIssueKind::StaleDocument,
                    severity: DataHealthSeverity::Info,
                    path: Some(obj.path.clone()),
                    summary: format!("鮮度低下: {}（{} 日間未更新）", obj.title, days),
                    suggestion: "ステータスを見直すか、最新情報を追記してください".to_owned(),
                    alias_key: None,
                    canonical_key: None,
                    entity_canonical_id: None,
                    entity_canonical_label: None,
                });
            }
        }
    }

    let mut unclassified_sensitive_count = 0usize;
    const SENSITIVE_PROP_KEYS: &[&str] = &[
        "amount",
        "budget",
        "invoice",
        "contract",
        "salary",
        "personal_id",
        "my_number",
    ];
    for obj in objects {
        if is_sidecar_meta_path(&obj.path)
            || matches!(
                obj.doc_type.as_deref(),
                Some("base-view" | "ontology-crosswalk" | "ontology-action" | "file-meta")
            )
        {
            continue;
        }
        let has_sensitive_signal = obj.kind == BaseObjectKind::Credential
            || SENSITIVE_PROP_KEYS
                .iter()
                .any(|k| obj.resolve_value(k, crosswalk).is_some());
        let policy = match taxonomy {
            Some(tax) => obj.effective_classification_with_taxonomy(tax),
            None => obj.effective_classification(),
        };
        if has_sensitive_signal && policy.highest_level.is_none() {
            unclassified_sensitive_count += 1;
            issues.push(DataHealthIssue {
                kind: DataHealthIssueKind::UnclassifiedSensitive,
                severity: DataHealthSeverity::Warning,
                path: Some(obj.path.clone()),
                summary: format!("機密区分未設定: {}（金額・契約・資格情報を含む）", obj.title),
                suggestion: "タグまたはサイドカーに機密区分（例: 社外秘 / 機密性2 / TLP:AMBER）を付与してください".to_owned(),
                alias_key: None,
                canonical_key: None,
                entity_canonical_id: None,
                entity_canonical_label: None,
            });
        }
    }

    issues.sort_by(|a, b| a.severity.cmp(&b.severity).then_with(|| a.summary.cmp(&b.summary)));
    DataHealthReport {
        total_objects: non_sidecar_paths.len(),
        issue_count: issues.len(),
        drift_count,
        variant_count,
        stale_count,
        orphan_sidecar_count,
        unclassified_sensitive_count,
        issues,
    }
}

// ---------------------------------------------------------------------------
// Phase 2B: Actionable Entity Unification, Data Lineage & Binding IR Bridge
// ---------------------------------------------------------------------------

/// One deterministic file change planned by [`plan_entity_unification`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EntityUnifyChange {
    pub path: String,
    pub target_write_path: String,
    pub is_sidecar: bool,
    pub property_key: String,
    pub old_value: String,
    pub new_value: String,
}

/// Previewable plan for unifying entity surface-form variants across a Vault.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EntityUnifyPlan {
    pub canonical_id: String,
    pub property_key: String,
    pub canonical_label: String,
    pub changes: Vec<EntityUnifyChange>,
    pub unchanged_count: usize,
}

/// Build a deterministic unification plan for `cluster` -> `canonical_label`.
/// Markdown notes are targeted for surgical Frontmatter updates; non-Markdown files
/// are targeted via non-destructive `.meta.md` sidecars so binaries remain untouched.
pub fn plan_entity_unification(
    cluster: &EntityCluster,
    canonical_label: &str,
    objects: &[VaultObjectRecord],
) -> EntityUnifyPlan {
    let target_label = canonical_label.trim();
    let mut changes = Vec::new();
    let mut unchanged_count = 0usize;
    let mut seen_paths = BTreeSet::new();

    for mention in &cluster.mentions {
        if !seen_paths.insert(mention.path.clone()) {
            continue;
        }
        if mention.raw_value == target_label {
            unchanged_count += 1;
            continue;
        }
        let obj = objects.iter().find(|o| o.path == mention.path);
        let is_md = mention.kind == BaseObjectKind::Markdown && !is_sidecar_meta_path(&mention.path);
        let (target_write_path, is_sidecar) = if is_md {
            (mention.path.clone(), false)
        } else {
            let sc = obj
                .and_then(|o| o.sidecar_path.clone())
                .unwrap_or_else(|| default_sidecar_path(&mention.path));
            (sc, true)
        };
        // Preserve the original raw key on Markdown when possible, otherwise canonical key.
        let write_key = obj
            .and_then(|o| o.properties.get(&cluster.property_key))
            .map(|p| p.raw_key.clone())
            .unwrap_or_else(|| cluster.property_key.clone());

        changes.push(EntityUnifyChange {
            path: mention.path.clone(),
            target_write_path,
            is_sidecar,
            property_key: write_key,
            old_value: mention.raw_value.clone(),
            new_value: target_label.to_owned(),
        });
    }

    EntityUnifyPlan {
        canonical_id: cluster.canonical_id.clone(),
        property_key: cluster.property_key.clone(),
        canonical_label: target_label.to_owned(),
        changes,
        unchanged_count,
    }
}

/// Typed edge kind in a Vault Data Lineage graph.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LineageEdgeKind {
    SidecarOf,
    MappedByCrosswalk,
    SubmittedReceiptFor,
    SharesEntity,
}

impl LineageEdgeKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::SidecarOf => "sidecar_of",
            Self::MappedByCrosswalk => "mapped_by",
            Self::SubmittedReceiptFor => "receipt_for",
            Self::SharesEntity => "shares_entity",
        }
    }
}

/// Directed edge representing provenance, sidecar attachment, crosswalk mapping, or entity sharing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LineageEdge {
    pub from_path: String,
    pub to_path: String,
    pub kind: LineageEdgeKind,
    pub detail: String,
}

/// Vault-wide typed Data Lineage graph.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LineageGraph {
    pub node_count: usize,
    pub edges: Vec<LineageEdge>,
}

/// Build a typed Data Lineage graph across all Vault objects, sidecars, Crosswalks, and entities.
pub fn build_vault_lineage(
    objects: &[VaultObjectRecord],
    crosswalk: Option<&PropertyCrosswalk>,
) -> LineageGraph {
    let mut nodes: BTreeSet<String> = BTreeSet::new();
    let mut edges: Vec<LineageEdge> = Vec::new();

    for obj in objects {
        nodes.insert(obj.path.clone());
        if let Some(sc) = &obj.sidecar_path {
            nodes.insert(sc.clone());
            edges.push(LineageEdge {
                from_path: sc.clone(),
                to_path: obj.path.clone(),
                kind: LineageEdgeKind::SidecarOf,
                detail: "非破壊メタデータ".to_owned(),
            });
        }
        if obj
            .doc_type
            .as_deref()
            .is_some_and(|t| t.eq_ignore_ascii_case("submission-receipt"))
        {
            if let Some(target) = obj
                .properties
                .get("source_document")
                .or_else(|| obj.properties.get("form_path"))
                .map(|p| p.value.display_text())
            {
                nodes.insert(target.clone());
                edges.push(LineageEdge {
                    from_path: obj.path.clone(),
                    to_path: target,
                    kind: LineageEdgeKind::SubmittedReceiptFor,
                    detail: "提出レシート".to_owned(),
                });
            }
        }
        if let Some(cw) = crosswalk {
            if !cw.path.is_empty() && obj.path != cw.path && !is_sidecar_meta_path(&obj.path) {
                for raw_key in obj.properties.keys() {
                    let canonical = cw.canonical_key_for(raw_key);
                    if canonical != *raw_key {
                        nodes.insert(cw.path.clone());
                        edges.push(LineageEdge {
                            from_path: cw.path.clone(),
                            to_path: obj.path.clone(),
                            kind: LineageEdgeKind::MappedByCrosswalk,
                            detail: format!("{raw_key} -> {canonical}"),
                        });
                    }
                }
            }
        }
    }

    // Link files that share the same resolved entity (bounded per cluster to avoid dense cliques).
    let clusters = resolve_vault_entities(objects, crosswalk, DEFAULT_ENTITY_KEYS);
    for cluster in clusters {
        if cluster.mentions.len() < 2 {
            continue;
        }
        let hub = &cluster.mentions[0].path;
        for other in cluster.mentions.iter().skip(1).take(12) {
            if other.path != *hub {
                edges.push(LineageEdge {
                    from_path: hub.clone(),
                    to_path: other.path.clone(),
                    kind: LineageEdgeKind::SharesEntity,
                    detail: format!("{}: {}", cluster.property_key, cluster.canonical_label),
                });
            }
        }
    }

    LineageGraph {
        node_count: nodes.len(),
        edges,
    }
}

/// Return all Lineage edges touching `target_path` (upstream & downstream impact analysis).
pub fn impact_analysis_for(target_path: &str, graph: &LineageGraph) -> Vec<LineageEdge> {
    graph
        .edges
        .iter()
        .filter(|e| e.from_path == target_path || e.to_path == target_path)
        .cloned()
        .collect()
}

/// Render a [`LineageGraph`] (or filtered edge list) as a Mermaid `flowchart LR` diagram.
pub fn render_lineage_mermaid(edges: &[LineageEdge], max_edges: usize) -> String {
    let mut out = String::from("flowchart LR\n");
    let mut id_map: BTreeMap<String, String> = BTreeMap::new();
    let mut next_id = 1usize;

    let mut get_id = |path: &str, buf: &mut String| -> String {
        if let Some(id) = id_map.get(path) {
            return id.clone();
        }
        let id = format!("N{next_id}");
        next_id += 1;
        let safe_label = path.replace('"', "'");
        buf.push_str(&format!("    {id}[\"{safe_label}\"]\n"));
        id_map.insert(path.to_owned(), id.clone());
        id
    };

    for edge in edges.iter().take(max_edges) {
        let from_id = get_id(&edge.from_path, &mut out);
        let to_id = get_id(&edge.to_path, &mut out);
        let label = format!("{}: {}", edge.kind.label(), edge.detail).replace('"', "'");
        out.push_str(&format!("    {from_id} -->|\"{label}\"| {to_id}\n"));
    }
    out
}

/// Convert a synthesized [`GoldenEntityRecord`] into a structured JSON payload compatible
/// with Binding IR (`app_get_binding_plan`) and Form Assist prefill workflows.
pub fn golden_record_to_prefill_payload(record: &GoldenEntityRecord) -> Value {
    let mut data = Map::new();
    data.insert(
        record.property_key.clone(),
        Value::String(record.canonical_label.clone()),
    );
    let mut provenance = Map::new();
    for attr in &record.attributes {
        data.insert(attr.key.clone(), Value::String(attr.value.clone()));
        provenance.insert(
            attr.key.clone(),
            serde_json::json!({
                "source_path": attr.source_path,
                "source_layer": attr.source_layer,
            }),
        );
    }
    serde_json::json!({
        "canonical_id": record.canonical_id,
        "canonical_label": record.canonical_label,
        "data": Value::Object(data),
        "provenance": Value::Object(provenance),
        "has_conflicts": !record.conflicts.is_empty(),
        "conflicts": record.conflicts,
    })
}

