// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Regime-agnostic core model: versioned ruleset snapshots, canonical decision
//! records, evidence references, ruleset diffing, and decision-record impact analysis.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::error::ComplianceError;

pub const RULESET_SNAPSHOT_SCHEMA: &str = "sorane.compliance.ruleset_snapshot.v1";
pub const DECISION_RECORD_SCHEMA: &str = "sorane.compliance.decision_record.v1";

/// Normative force of a rule (aligned with RFC 2119 / CR26).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum RuleForce {
    Must,
    MustNot,
    Should,
    ShouldNot,
    May,
}

impl RuleForce {
    pub fn from_str_lossy(value: &str) -> Self {
        match value.trim().to_ascii_uppercase().as_str() {
            "MUST" | "REQUIRED" => Self::Must,
            "MUST NOT" | "MUST_NOT" | "PROHIBITED" => Self::MustNot,
            "SHOULD" | "RECOMMENDED" => Self::Should,
            "SHOULD NOT" | "SHOULD_NOT" | "NOT RECOMMENDED" => Self::ShouldNot,
            _ => Self::May,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Must => "MUST",
            Self::MustNot => "MUST NOT",
            Self::Should => "SHOULD",
            Self::ShouldNot => "SHOULD NOT",
            Self::May => "MAY",
        }
    }

    /// Relative strictness rank used to flag force escalations during rule updates.
    pub fn strictness_rank(self) -> u8 {
        match self {
            Self::May => 0,
            Self::Should | Self::ShouldNot => 1,
            Self::Must | Self::MustNot => 2,
        }
    }
}

/// Optional reference from an individual rule to an artifact JSON Schema.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleSchemaRef {
    pub name: String,
    pub url: String,
}

/// Single normalized rule entry extracted from a versioned ruleset profile.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleEntry {
    pub rule_id: String,
    /// Top-level category (e.g. `"FRR"`, `"KSI"`, `"CTL"` for FedRAMP CR26).
    pub category: String,
    /// Ruleset or family code (e.g. `"SDR"`, `"CDS"`, `"CNA"`).
    pub ruleset: String,
    /// Subset identifier within the ruleset (if any, e.g. `"CSO"`, `"CSX"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subset: Option<String>,
    pub name: String,
    pub statement: String,
    pub force: RuleForce,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub following_information: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema_ref: Option<RuleSchemaRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_updated: Option<String>,
}

/// Immutable provenance binding to the exact versioned ruleset snapshot.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleSetBinding {
    /// Regime adapter identifier (e.g. `"fedramp-cr26"`, `"ismap"`).
    pub regime: String,
    pub baseline: String,
    pub release: String,
    pub version: String,
    pub profile: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub certification_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub certification_class: Option<String>,
    pub source_url: String,
    pub manifest_url: String,
    pub manifest_sha256: String,
    pub profile_sha256: String,
    pub schema_url: String,
    pub schema_sha256: String,
    pub fetched_at: String,
}

/// Normalized snapshot of a single imported versioned ruleset profile.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleSetSnapshot {
    pub schema: String,
    pub binding: RuleSetBinding,
    pub title: String,
    pub description: String,
    pub last_updated: String,
    pub rules: Vec<RuleEntry>,
}

/// Implementation status tracked in the canonical decision record.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImplementationStatus {
    Implemented,
    PartiallyImplemented,
    NotImplemented,
    NotApplicable,
}

impl ImplementationStatus {
    pub fn as_label(self) -> &'static str {
        match self {
            Self::Implemented => "Implemented",
            Self::PartiallyImplemented => "Partially Implemented",
            Self::NotImplemented => "Not Implemented",
            Self::NotApplicable => "Not Applicable",
        }
    }
}

/// Disclosure classification controlling whether evidence is bundled or URI-only.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DisclosureScope {
    #[default]
    Public,
    Restricted,
    AgencyOnly,
}

/// Reference to a supporting evidence item linked to a rule decision.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvidenceReference {
    pub uri: String,
    pub evidence_type: String,
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retrieved_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inline_text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_updated: Option<String>,
    #[serde(default)]
    pub disclosure: DisclosureScope,
}

/// Decision recorded for a single rule inside a [`DecisionRecord`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleDecision {
    pub rule_id: String,
    pub category: String,
    pub ruleset: String,
    pub name: String,
    pub statement: String,
    pub force: RuleForce,
    pub implementation_status: ImplementationStatus,
    pub implementation_explanation: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_implemented_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub customer_risk: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub validation_statements: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub assessment_statements: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tests: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidence: Vec<EvidenceReference>,
    pub last_updated: String,
    pub updated_by: String,
}

/// Metadata header attached to a canonical [`DecisionRecord`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecisionRecordMetadata {
    pub version: String,
    pub last_updated: String,
    pub update_source: String,
    pub overview_uri: String,
    pub ruleset_binding: RuleSetBinding,
}

/// Regime-agnostic canonical decision record (single source of truth).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecisionRecord {
    pub schema: String,
    pub metadata: DecisionRecordMetadata,
    pub decisions: Vec<RuleDecision>,
}

/// Aggregate implementation status counts across a [`DecisionRecord`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct StatusCounts {
    pub implemented: usize,
    pub partial: usize,
    pub not_impl: usize,
    pub na: usize,
}

impl DecisionRecord {
    /// Compute deterministic canonical JSON SHA-256 of this decision record.
    pub fn canonical_sha256(&self) -> String {
        let value = serde_json::to_value(self).expect("decision record serialization cannot fail");
        crate::hash::canonical_json_sha256(&value)
    }

    pub(crate) fn status_counts(&self) -> StatusCounts {
        let mut counts = StatusCounts::default();
        for d in &self.decisions {
            match d.implementation_status {
                ImplementationStatus::Implemented => counts.implemented += 1,
                ImplementationStatus::PartiallyImplemented => counts.partial += 1,
                ImplementationStatus::NotImplemented => counts.not_impl += 1,
                ImplementationStatus::NotApplicable => counts.na += 1,
            }
        }
        counts
    }
}

/// Options controlling skeleton generation from a [`RuleSetSnapshot`].
#[derive(Clone, Debug)]
pub struct SkeletonOptions {
    pub version: String,
    pub last_updated: String,
    pub update_source: String,
    pub overview_uri: String,
    /// When `Some`, optional (`MAY`) KSI rules not in this set are omitted from the skeleton.
    /// `MUST`, `MUST NOT`, `SHOULD`, `SHOULD NOT` rules and all non-KSI rules are always kept.
    pub selected_optional_rule_ids: Option<BTreeSet<String>>,
}

/// Generate a skeleton [`DecisionRecord`] populated from `snapshot`.
pub fn generate_decision_record_skeleton(
    snapshot: &RuleSetSnapshot,
    opts: &SkeletonOptions,
) -> DecisionRecord {
    let decisions = snapshot
        .rules
        .iter()
        .filter(|rule| {
            if rule.category == "KSI" && rule.force == RuleForce::May {
                match &opts.selected_optional_rule_ids {
                    Some(selected) => selected.contains(&rule.rule_id),
                    None => true,
                }
            } else {
                true
            }
        })
        .map(|rule| RuleDecision {
            rule_id: rule.rule_id.clone(),
            category: rule.category.clone(),
            ruleset: rule.ruleset.clone(),
            name: rule.name.clone(),
            statement: rule.statement.clone(),
            force: rule.force,
            implementation_status: ImplementationStatus::NotImplemented,
            implementation_explanation: String::new(),
            not_implemented_reason: None,
            customer_risk: None,
            validation_statements: Vec::new(),
            assessment_statements: Vec::new(),
            tests: Vec::new(),
            evidence: Vec::new(),
            last_updated: opts.last_updated.clone(),
            updated_by: opts.update_source.clone(),
        })
        .collect();

    DecisionRecord {
        schema: DECISION_RECORD_SCHEMA.to_string(),
        metadata: DecisionRecordMetadata {
            version: opts.version.clone(),
            last_updated: opts.last_updated.clone(),
            update_source: opts.update_source.clone(),
            overview_uri: opts.overview_uri.clone(),
            ruleset_binding: snapshot.binding.clone(),
        },
        decisions,
    }
}

/// Patch payload applied to a single rule in a [`DecisionRecord`].
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RuleDecisionUpdate {
    pub rule_id: String,
    pub implementation_status: ImplementationStatus,
    pub implementation_explanation: String,
    #[serde(default)]
    pub not_implemented_reason: Option<String>,
    #[serde(default)]
    pub customer_risk: Option<String>,
    #[serde(default)]
    pub validation_statements: Vec<String>,
    #[serde(default)]
    pub assessment_statements: Vec<String>,
    #[serde(default)]
    pub tests: Vec<String>,
    #[serde(default)]
    pub evidence: Vec<EvidenceReference>,
    pub last_updated: String,
    pub updated_by: String,
}

/// Update an existing rule decision in place, advancing the record metadata timestamp.
pub fn update_rule_decision(
    record: &mut DecisionRecord,
    update: RuleDecisionUpdate,
) -> Result<(), ComplianceError> {
    let Some(entry) = record
        .decisions
        .iter_mut()
        .find(|d| d.rule_id == update.rule_id)
    else {
        return Err(ComplianceError::RuleNotFound {
            rule_id: update.rule_id,
        });
    };
    entry.implementation_status = update.implementation_status;
    entry.implementation_explanation = update.implementation_explanation;
    entry.not_implemented_reason = update.not_implemented_reason;
    entry.customer_risk = update.customer_risk;
    entry.validation_statements = update.validation_statements;
    entry.assessment_statements = update.assessment_statements;
    entry.tests = update.tests;
    entry.evidence = update.evidence;
    entry.last_updated = update.last_updated.clone();
    entry.updated_by = update.updated_by.clone();

    record.metadata.last_updated = update.last_updated;
    record.metadata.update_source = update.updated_by;
    Ok(())
}

/// Description of a statement edit between two ruleset versions.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatementChange {
    pub rule_id: String,
    pub old_statement: String,
    pub new_statement: String,
}

/// Description of a normative force change between two ruleset versions.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForceChange {
    pub rule_id: String,
    pub old_force: RuleForce,
    pub new_force: RuleForce,
    pub escalated: bool,
}

/// Structured diff between two [`RuleSetSnapshot`] versions.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleSetDiff {
    pub old_release: String,
    pub new_release: String,
    pub profile: String,
    pub added: Vec<RuleEntry>,
    pub removed: Vec<RuleEntry>,
    pub statement_changed: Vec<StatementChange>,
    pub force_changed: Vec<ForceChange>,
}

/// Compare two [`RuleSetSnapshot`] versions and report added, removed,
/// statement-changed, and force-changed rules.
pub fn diff_rule_sets(old: &RuleSetSnapshot, new: &RuleSetSnapshot) -> RuleSetDiff {
    let old_map: BTreeMap<&str, &RuleEntry> =
        old.rules.iter().map(|r| (r.rule_id.as_str(), r)).collect();
    let new_map: BTreeMap<&str, &RuleEntry> =
        new.rules.iter().map(|r| (r.rule_id.as_str(), r)).collect();

    let mut added = Vec::new();
    let mut removed = Vec::new();
    let mut statement_changed = Vec::new();
    let mut force_changed = Vec::new();

    for (id, new_rule) in &new_map {
        match old_map.get(id) {
            None => added.push((*new_rule).clone()),
            Some(old_rule) => {
                if old_rule.statement != new_rule.statement {
                    statement_changed.push(StatementChange {
                        rule_id: (*id).to_string(),
                        old_statement: old_rule.statement.clone(),
                        new_statement: new_rule.statement.clone(),
                    });
                }
                if old_rule.force != new_rule.force {
                    let escalated =
                        new_rule.force.strictness_rank() > old_rule.force.strictness_rank();
                    force_changed.push(ForceChange {
                        rule_id: (*id).to_string(),
                        old_force: old_rule.force,
                        new_force: new_rule.force,
                        escalated,
                    });
                }
            }
        }
    }

    for (id, old_rule) in &old_map {
        if !new_map.contains_key(id) {
            removed.push((*old_rule).clone());
        }
    }

    RuleSetDiff {
        old_release: old.binding.release.clone(),
        new_release: new.binding.release.clone(),
        profile: new.binding.profile.clone(),
        added,
        removed,
        statement_changed,
        force_changed,
    }
}

/// Kind of impact a ruleset update has on an existing [`DecisionRecord`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImpactKind {
    NewRuleMissingDecision,
    ExistingDecisionRemovedFromRuleset,
    StatementNeedsReview,
    ForceEscalated,
    ForceRelaxed,
}

/// Impact entry linking a ruleset diff item to an existing decision record.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecisionImpact {
    pub rule_id: String,
    pub kind: ImpactKind,
    pub current_status: Option<ImplementationStatus>,
    pub summary: String,
}

/// Assess how a [`RuleSetDiff`] affects an existing [`DecisionRecord`].
pub fn assess_decision_record_impact(
    diff: &RuleSetDiff,
    record: &DecisionRecord,
) -> Vec<DecisionImpact> {
    let by_id: BTreeMap<&str, &RuleDecision> = record
        .decisions
        .iter()
        .map(|d| (d.rule_id.as_str(), d))
        .collect();
    let mut impacts = Vec::new();

    for rule in &diff.added {
        if !by_id.contains_key(rule.rule_id.as_str()) {
            impacts.push(DecisionImpact {
                rule_id: rule.rule_id.clone(),
                kind: ImpactKind::NewRuleMissingDecision,
                current_status: None,
                summary: format!(
                    "New {} rule added in {}: {}",
                    rule.force.as_str(),
                    diff.new_release,
                    rule.name
                ),
            });
        }
    }

    for rule in &diff.removed {
        if let Some(existing) = by_id.get(rule.rule_id.as_str()) {
            impacts.push(DecisionImpact {
                rule_id: rule.rule_id.clone(),
                kind: ImpactKind::ExistingDecisionRemovedFromRuleset,
                current_status: Some(existing.implementation_status),
                summary: format!(
                    "Rule removed in {} but still present in decision record",
                    diff.new_release
                ),
            });
        }
    }

    for ch in &diff.statement_changed {
        if let Some(existing) = by_id.get(ch.rule_id.as_str()) {
            impacts.push(DecisionImpact {
                rule_id: ch.rule_id.clone(),
                kind: ImpactKind::StatementNeedsReview,
                current_status: Some(existing.implementation_status),
                summary: "Rule statement changed; re-verify existing explanation and evidence"
                    .to_string(),
            });
        }
    }

    for ch in &diff.force_changed {
        if let Some(existing) = by_id.get(ch.rule_id.as_str()) {
            let kind = if ch.escalated {
                ImpactKind::ForceEscalated
            } else {
                ImpactKind::ForceRelaxed
            };
            impacts.push(DecisionImpact {
                rule_id: ch.rule_id.clone(),
                kind,
                current_status: Some(existing.implementation_status),
                summary: format!(
                    "Normative force changed from {} to {}",
                    ch.old_force.as_str(),
                    ch.new_force.as_str()
                ),
            });
        }
    }

    impacts
}
