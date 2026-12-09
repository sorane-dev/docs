// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Vault-wide cross-file impact analysis across software specifications,
//! international standards, and municipal FAQ datasets.
//!
//! Tracks definitions and references for `REQ-*`, `ADR-*`, `SCR-*`, `FAQ-*`,
//! `RFC*`, `ISO*`/`IEC*`, and `ITU*` identifiers across an entire Markdown Vault.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct EntityLocation {
    pub file: String,
    pub line: usize,
    pub context: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct VaultEntitySummary {
    pub id: String,
    pub kind: &'static str,
    pub defined_in: Vec<EntityLocation>,
    pub referenced_in: Vec<EntityLocation>,
    pub cross_file_refs: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct FocusImpactResult {
    pub focus_id: String,
    pub kind: &'static str,
    pub defined_in: Vec<EntityLocation>,
    pub direct_references: Vec<EntityLocation>,
    pub impacted_files: Vec<String>,
    pub related_ids: Vec<String>,
    pub summary_markdown: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct VaultImpactReport {
    pub file_count: usize,
    pub entity_count: usize,
    pub entities: Vec<VaultEntitySummary>,
    pub unresolved_references: Vec<String>,
    pub orphan_definitions: Vec<String>,
    pub focus_impact: Option<FocusImpactResult>,
}

fn classify_entity_id(id: &str) -> Option<&'static str> {
    if id.starts_with("REQ-") && id.len() > 4 {
        Some("requirement")
    } else if id.starts_with("ADR-") && id.len() > 4 {
        Some("adr")
    } else if id.starts_with("SCR-") && id.len() > 4 {
        Some("screen")
    } else if id.starts_with("FAQ-") && id.len() > 4 {
        Some("faq")
    } else if id.starts_with("RFC") && id.len() >= 4 && id[3..].bytes().all(|b| b.is_ascii_digit()) {
        Some("ietf_rfc")
    } else if id.starts_with("ISO") || id.starts_with("IEC") {
        Some("iso_iec_standard")
    } else if id.starts_with("ITU") {
        Some("itu_recommendation")
    } else {
        None
    }
}

fn normalize_id_token(raw: &str) -> Option<String> {
    let trimmed = raw
        .trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_' && c != '.');
    if trimmed.is_empty() {
        return None;
    }
    // Normalize Gherkin tag form `@REQ_001` -> `REQ-001`, `@ADR_012` -> `ADR-012`
    let normalized = if let Some(rest) = trimmed.strip_prefix("REQ_") {
        format!("REQ-{}", rest.replace('_', "-"))
    } else if let Some(rest) = trimmed.strip_prefix("ADR_") {
        format!("ADR-{}", rest.replace('_', "-"))
    } else if let Some(rest) = trimmed.strip_prefix("SCR_") {
        format!("SCR-{}", rest.replace('_', "-"))
    } else if let Some(rest) = trimmed.strip_prefix("FAQ_") {
        format!("FAQ-{}", rest.replace('_', "-"))
    } else {
        trimmed.to_owned()
    };
    classify_entity_id(&normalized).map(|_| normalized)
}

fn extract_ids_from_line(line: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut seen = BTreeSet::new();

    // 1. Wikilinks / standard citations: [[RFC9052]], [[FAQ-TAX-001]], [[ISO27001|ISO 27001]]
    let mut rest = line;
    while let Some(open) = rest.find("[[") {
        let after_open = &rest[open + 2..];
        if let Some(close) = after_open.find("]]") {
            let inner = &after_open[..close];
            let target = inner.split('|').next().unwrap_or(inner).trim();
            if let Some(id) = normalize_id_token(target) {
                if seen.insert(id.clone()) {
                    found.push(id);
                }
            }
            rest = &after_open[close + 2..];
        } else {
            break;
        }
    }

    // 2. General token scan for REQ-*, ADR-*, SCR-*, FAQ-*, @REQ_*, RFCxxxx
    for raw_tok in line.split(|c: char| {
        !(c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
    }) {
        if raw_tok.len() < 4 {
            continue;
        }
        if let Some(id) = normalize_id_token(raw_tok) {
            if seen.insert(id.clone()) {
                found.push(id);
            }
        }
    }

    found
}

fn scan_file(
    file_name: &str,
    content: &str,
    defs: &mut BTreeMap<String, Vec<EntityLocation>>,
    refs: &mut BTreeMap<String, Vec<EntityLocation>>,
    file_entities: &mut BTreeMap<String, BTreeSet<String>>,
) {
    let mut in_frontmatter = false;
    let mut frontmatter_done = false;
    let mut in_fence = false;
    let mut fence_lang = String::new();

    for (idx, line) in content.lines().enumerate() {
        let line_no = idx + 1;
        let trimmed = line.trim();

        if line_no == 1 && trimmed == "---" {
            in_frontmatter = true;
            continue;
        }
        if in_frontmatter {
            if trimmed == "---" {
                in_frontmatter = false;
                frontmatter_done = true;
                continue;
            }
            if let Some(val) = trimmed.strip_prefix("faq_id:") {
                if let Some(id) = normalize_id_token(val.trim().trim_matches('"')) {
                    defs.entry(id.clone()).or_default().push(EntityLocation {
                        file: file_name.to_owned(),
                        line: line_no,
                        context: trimmed.to_owned(),
                    });
                    file_entities.entry(file_name.to_owned()).or_default().insert(id);
                }
            }
            continue;
        }
        let _ = frontmatter_done;

        if trimmed.starts_with("```") {
            if in_fence {
                in_fence = false;
                fence_lang.clear();
            } else {
                in_fence = true;
                fence_lang = trimmed
                    .trim_start_matches('`')
                    .split_whitespace()
                    .next()
                    .unwrap_or("")
                    .to_ascii_lowercase();
            }
            continue;
        }

        let ids = extract_ids_from_line(trimmed);
        if ids.is_empty() {
            continue;
        }

        let is_table_first_col_def = |id: &str| -> bool {
            if !trimmed.starts_with('|') {
                return false;
            }
            let first_cell = trimmed.trim_start_matches('|').split('|').next().unwrap_or("").trim();
            normalize_id_token(first_cell).as_deref() == Some(id)
        };

        for id in ids {
            file_entities
                .entry(file_name.to_owned())
                .or_default()
                .insert(id.clone());

            let is_def = if in_fence {
                match fence_lang.as_str() {
                    "adr" => trimmed.starts_with("id:") && trimmed.contains(&id),
                    "ui-spec" => trimmed.starts_with("screen_id:") && trimmed.contains(&id),
                    "references" | "normative-refs" => {
                        (trimmed.starts_with("- id:") || trimmed.starts_with("id:"))
                            && trimmed.contains(&id)
                    }
                    _ => false,
                }
            } else {
                trimmed.starts_with('#') || is_table_first_col_def(&id)
            };

            let loc = EntityLocation {
                file: file_name.to_owned(),
                line: line_no,
                context: trimmed.chars().take(120).collect(),
            };
            if is_def {
                defs.entry(id).or_default().push(loc);
            } else {
                refs.entry(id).or_default().push(loc);
            }
        }
    }
}

/// Analyze cross-file entity definitions, references, unresolved citations, orphan definitions,
/// and change-impact blast radius across a set of Markdown documents.
pub fn analyze_vault_impact(
    files: &BTreeMap<String, String>,
    focus_id: Option<&str>,
) -> VaultImpactReport {
    let mut defs: BTreeMap<String, Vec<EntityLocation>> = BTreeMap::new();
    let mut refs: BTreeMap<String, Vec<EntityLocation>> = BTreeMap::new();
    let mut file_entities: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();

    for (name, content) in files {
        scan_file(name, content, &mut defs, &mut refs, &mut file_entities);
    }

    let mut all_ids = BTreeSet::new();
    all_ids.extend(defs.keys().cloned());
    all_ids.extend(refs.keys().cloned());

    let mut entities = Vec::with_capacity(all_ids.len());
    let mut unresolved_references = Vec::new();
    let mut orphan_definitions = Vec::new();

    for id in &all_ids {
        let kind = classify_entity_id(id).unwrap_or("entity");
        let d = defs.get(id).cloned().unwrap_or_default();
        let r = refs.get(id).cloned().unwrap_or_default();
        let def_files: BTreeSet<&str> = d.iter().map(|l| l.file.as_str()).collect();
        let cross_file_refs = r
            .iter()
            .filter(|l| !def_files.is_empty() && !def_files.contains(l.file.as_str()))
            .count();

        if d.is_empty() && !r.is_empty() {
            unresolved_references.push(id.clone());
        } else if !d.is_empty() && r.is_empty() {
            orphan_definitions.push(id.clone());
        }

        entities.push(VaultEntitySummary {
            id: id.clone(),
            kind,
            defined_in: d,
            referenced_in: r,
            cross_file_refs,
        });
    }

    let focus_impact = focus_id
        .and_then(normalize_id_token)
        .map(|fid| {
            let kind = classify_entity_id(&fid).unwrap_or("entity");
            let d = defs.get(&fid).cloned().unwrap_or_default();
            let r = refs.get(&fid).cloned().unwrap_or_default();
            let mut impacted_files_set = BTreeSet::new();
            for loc in d.iter().chain(r.iter()) {
                impacted_files_set.insert(loc.file.clone());
            }
            let mut related_ids_set = BTreeSet::new();
            for f in &impacted_files_set {
                if let Some(ids_in_file) = file_entities.get(f) {
                    for other in ids_in_file {
                        if other != &fid {
                            related_ids_set.insert(other.clone());
                        }
                    }
                }
            }
            let impacted_files: Vec<String> = impacted_files_set.into_iter().collect();
            let related_ids: Vec<String> = related_ids_set.into_iter().collect();

            let mut summary = format!(
                "### Impact Analysis: `{fid}` ({kind})\n\n| Role | File | Line | Context |\n| --- | --- | ---: | --- |\n"
            );
            for loc in &d {
                summary.push_str(&format!(
                    "| Defined | `{}` | {} | {} |\n",
                    loc.file,
                    loc.line,
                    loc.context.replace('|', "\\|")
                ));
            }
            for loc in &r {
                summary.push_str(&format!(
                    "| Referenced | `{}` | {} | {} |\n",
                    loc.file,
                    loc.line,
                    loc.context.replace('|', "\\|")
                ));
            }
            if !related_ids.is_empty() {
                summary.push_str(&format!(
                    "\n**Co-occurring / Related IDs**: {}\n",
                    related_ids
                        .iter()
                        .map(|s| format!("`{s}`"))
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
            }

            FocusImpactResult {
                focus_id: fid,
                kind,
                defined_in: d,
                direct_references: r,
                impacted_files,
                related_ids,
                summary_markdown: summary,
            }
        });

    VaultImpactReport {
        file_count: files.len(),
        entity_count: entities.len(),
        entities,
        unresolved_references,
        orphan_definitions,
        focus_impact,
    }
}
