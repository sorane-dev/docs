// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Document sensitivity label detection (Microsoft Purview / MIP unencrypted
//! OOXML labels, custom properties, Markdown frontmatter, PDF metadata) and
//! shared AI / export DLP guard policy evaluation.

use std::collections::BTreeMap;

use ibis_doc_model::{CustomProperty, CustomPropertyValue, DocProperties, Rgb};
use ibis_ooxml::package::Package;
use ibis_pdf::{CosObj, PdfContainer};
use serde::{Deserialize, Serialize};

pub use crate::classification_stamp::{
    ApplyLabelOptions, ApplyLabelReport, RemoveLabelOptions, RemoveLabelReport,
    apply_classification_label, apply_classification_to_presentation,
    remove_classification_from_presentation, remove_classification_label,
};
pub use crate::classification_taxonomy::{
    ClassificationTaxonomy, EffectivePolicySummary, ResolvedTag, TagCategory, TagDefinition,
    TagPolicy, apply_filename_prefix, builtin_profile, builtin_profiles, profile_corporate,
    profile_nco_gov, profile_tlp, strip_filename_prefix,
};

/// Canonical OOXML `docProps/custom.xml` and PDF `/Info` property names for Sorane
/// classification & handling metadata.
pub const PROP_SENSITIVITY: &str = "Sensitivity";
pub const PROP_LEVEL: &str = "Sorane_SensitivityLevel";
pub const PROP_PROFILE: &str = "Sorane_ClassificationProfile";
pub const PROP_TAGS: &str = "Sorane_ClassificationTags";
pub const PROP_DISTRIBUTION_SCOPE: &str = "Sorane_DistributionScope";
pub const PROP_DISTRIBUTION_PURPOSE: &str = "Sorane_DistributionPurpose";
pub const PROP_HANDLING_NOTICE: &str = "Sorane_HandlingNotice";
pub const PROP_OWNER: &str = "Sorane_Owner";
pub const PROP_CONTACT: &str = "Sorane_Contact";
pub const PROP_VALID_UNTIL: &str = "Sorane_ValidUntil";

/// All Sorane-managed classification property names (used for idempotent replacement).
pub const ALL_SORANE_PROPERTY_NAMES: &[&str] = &[
    PROP_SENSITIVITY,
    PROP_LEVEL,
    PROP_PROFILE,
    PROP_TAGS,
    PROP_DISTRIBUTION_SCOPE,
    PROP_DISTRIBUTION_PURPOSE,
    PROP_HANDLING_NOTICE,
    PROP_OWNER,
    PROP_CONTACT,
    PROP_VALID_UNTIL,
];

/// Ordered confidentiality / sensitivity classification levels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SensitivityLevel {
    Public,
    Internal,
    Confidential,
    Restricted,
}

/// Visual badge color palette for a classification level.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BadgeColors {
    pub bg: Rgb,
    pub text: Rgb,
    pub border: Rgb,
}

impl SensitivityLevel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Public => "public",
            Self::Internal => "internal",
            Self::Confidential => "confidential",
            Self::Restricted => "restricted",
        }
    }

    pub fn parse_exact(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "public" | "公開" => Some(Self::Public),
            "internal" | "社内" | "社内限り" | "組織内" => Some(Self::Internal),
            "confidential" | "社外秘" | "関係者限り" | "取扱注意" | "部外秘" => {
                Some(Self::Confidential)
            }
            "restricted" | "highly_confidential" | "secret" | "極秘" | "厳秘" | "機密" => {
                Some(Self::Restricted)
            }
            _ => None,
        }
    }

    pub fn ascii_tag(self) -> &'static str {
        match self {
            Self::Public => "PUBLIC",
            Self::Internal => "INTERNAL",
            Self::Confidential => "CONFIDENTIAL",
            Self::Restricted => "RESTRICTED",
        }
    }

    pub fn default_display_name(self) -> &'static str {
        match self {
            Self::Public => "公開",
            Self::Internal => "社内限り",
            Self::Confidential => "社外秘",
            Self::Restricted => "極秘",
        }
    }

    pub fn badge_colors(self) -> BadgeColors {
        match self {
            Self::Restricted => BadgeColors {
                bg: Rgb(0xB91C1C),
                text: Rgb::WHITE,
                border: Rgb(0x991B1B),
            },
            Self::Confidential => BadgeColors {
                bg: Rgb(0xC2410C),
                text: Rgb::WHITE,
                border: Rgb(0x9A3412),
            },
            Self::Internal => BadgeColors {
                bg: Rgb(0x1D4ED8),
                text: Rgb::WHITE,
                border: Rgb(0x1E40AF),
            },
            Self::Public => BadgeColors {
                bg: Rgb(0x15803D),
                text: Rgb::WHITE,
                border: Rgb(0x166534),
            },
        }
    }

    pub fn pdf_rgb(self) -> [f32; 3] {
        let c = self.badge_colors().bg.0;
        [
            ((c >> 16) & 0xFF) as f32 / 255.0,
            ((c >> 8) & 0xFF) as f32 / 255.0,
            (c & 0xFF) as f32 / 255.0,
        ]
    }

    pub fn requires_dlp_guard(self) -> bool {
        matches!(self, Self::Confidential | Self::Restricted)
    }
}

/// Where visual classification labels should be rendered in slides or documents.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LabelPlacement {
    /// Format-appropriate default: top-right pill badge + scope/purpose footer on slides;
    /// top header banner on DOCX/PDF; print header on XLSX.
    #[default]
    Auto,
    /// Top-right classification pill badge only (slides / PDF).
    Badge,
    /// Top header banner only.
    Header,
    /// Bottom footer banner only.
    Footer,
    /// Both top header/badge and bottom footer banner.
    HeaderAndFooter,
    /// Write metadata only; do not embed visual labels.
    MetadataOnly,
    /// Disable visual label embedding (alias of `MetadataOnly` in frontmatter).
    None,
}

impl LabelPlacement {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().replace('-', "_").as_str() {
            "auto" | "default" => Some(Self::Auto),
            "badge" | "pill" => Some(Self::Badge),
            "header" | "top" => Some(Self::Header),
            "footer" | "bottom" => Some(Self::Footer),
            "header_and_footer" | "both" | "top_and_bottom" => Some(Self::HeaderAndFooter),
            "metadata_only" | "meta_only" | "metadata" => Some(Self::MetadataOnly),
            "none" | "off" | "false" => Some(Self::None),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Badge => "badge",
            Self::Header => "header",
            Self::Footer => "footer",
            Self::HeaderAndFooter => "header_and_footer",
            Self::MetadataOnly => "metadata_only",
            Self::None => "none",
        }
    }

    pub fn renders_visual(self) -> bool {
        !matches!(self, Self::MetadataOnly | Self::None)
    }
}

/// Where a sensitivity label was extracted from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SensitivityLabelSource {
    MicrosoftPurview,
    CustomProperty,
    MarkdownFrontmatter,
    PdfMetadata,
}

/// Detected or configured sensitivity label and distribution/handling metadata on a document.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SensitivityLabel {
    pub level: SensitivityLevel,
    pub display_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub distribution_scope: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub distribution_purpose: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handling_notice: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contact: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub valid_until: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub site_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub set_date: Option<String>,
    pub source: SensitivityLabelSource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effective_policy: Option<EffectivePolicySummary>,
}

impl SensitivityLabel {
    /// Construct a new classification label from a human-readable display name.
    pub fn from_name(display_name: impl Into<String>) -> Self {
        let display_name = display_name.into().trim().to_string();
        let level = classify_label_name(&display_name);
        Self {
            level,
            display_name: if display_name.is_empty() {
                level.default_display_name().to_string()
            } else {
                display_name
            },
            profile: None,
            tags: Vec::new(),
            distribution_scope: None,
            distribution_purpose: None,
            handling_notice: None,
            owner: None,
            contact: None,
            valid_until: None,
            label_id: None,
            site_id: None,
            set_date: None,
            source: SensitivityLabelSource::CustomProperty,
            effective_policy: None,
        }
    }

    /// Construct a classification label from structured tags (e.g. NCO CIA ratings + handling
    /// restrictions, corporate tiers, TLP, or custom organization tags) resolved against a taxonomy.
    pub fn from_tags(
        tags: Vec<String>,
        profile: Option<&str>,
        taxonomy: Option<&ClassificationTaxonomy>,
    ) -> Self {
        let owned_tax;
        let tax = match taxonomy {
            Some(t) => t,
            None => {
                owned_tax = profile
                    .and_then(builtin_profile)
                    .unwrap_or_else(ClassificationTaxonomy::builtin_default);
                &owned_tax
            }
        };
        let clean_tags: Vec<String> = tags
            .into_iter()
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty())
            .collect();
        let summary = tax.resolve_tags(&clean_tags);
        let level = summary.highest_level.unwrap_or_else(|| {
            clean_tags
                .first()
                .map(|t| classify_label_name(t))
                .unwrap_or(SensitivityLevel::Internal)
        });
        let display_name = summary
            .primary_badge_label
            .clone()
            .or_else(|| clean_tags.first().cloned())
            .unwrap_or_else(|| level.default_display_name().to_string());
        let canonical_tags = if !summary.resolved_tags.is_empty() {
            summary
                .resolved_tags
                .iter()
                .map(|t| t.label.clone())
                .collect()
        } else {
            clean_tags
        };
        let resolved_profile = profile
            .map(|p| p.trim().to_string())
            .filter(|p| !p.is_empty())
            .or_else(|| {
                (tax.profile != "default" && !tax.profile.trim().is_empty())
                    .then(|| tax.profile.clone())
            });
        Self {
            level,
            display_name,
            profile: resolved_profile,
            tags: canonical_tags,
            distribution_scope: None,
            distribution_purpose: None,
            handling_notice: None,
            owner: None,
            contact: None,
            valid_until: None,
            label_id: None,
            site_id: None,
            set_date: None,
            source: SensitivityLabelSource::CustomProperty,
            effective_policy: Some(summary),
        }
    }

    /// Return the tag tokens used to evaluate policy (explicit `tags` if present, otherwise `display_name`).
    pub fn effective_tag_inputs(&self) -> Vec<String> {
        if !self.tags.is_empty() {
            self.tags.clone()
        } else if !self.display_name.trim().is_empty() {
            vec![self.display_name.trim().to_string()]
        } else {
            Vec::new()
        }
    }

    /// Evaluate the effective policy summary against the supplied taxonomy without mutating `self`.
    pub fn evaluate_policy(&self, taxonomy: &ClassificationTaxonomy) -> EffectivePolicySummary {
        taxonomy.resolve_tags(&self.effective_tag_inputs())
    }

    /// Resolve this label's tags against `taxonomy`, updating `effective_policy`, `level` (when
    /// the taxonomy assigns one), and canonical tag labels.
    pub fn resolve_with_taxonomy(&mut self, taxonomy: &ClassificationTaxonomy) {
        let summary = self.evaluate_policy(taxonomy);
        if let Some(lvl) = summary.highest_level {
            self.level = lvl;
        }
        if self.display_name.trim().is_empty()
            && let Some(primary) = &summary.primary_badge_label
        {
            self.display_name = primary.clone();
        }
        if !self.tags.is_empty() && !summary.resolved_tags.is_empty() {
            self.tags = summary
                .resolved_tags
                .iter()
                .map(|t| t.label.clone())
                .collect();
        }
        if self.profile.is_none() && taxonomy.profile != "default" && !taxonomy.profile.is_empty() {
            self.profile = Some(taxonomy.profile.clone());
        }
        self.effective_policy = Some(summary);
    }

    /// Tags other than the primary badge label (e.g. `["完全性2", "複製禁止"]`), shown alongside
    /// scope/purpose in banners and footers without duplicating the primary badge.
    pub fn secondary_tags(&self) -> Vec<String> {
        let primary = self.format_badge_text();
        let primary_lower = primary.to_ascii_lowercase();
        let mut out = Vec::new();
        for tag in &self.tags {
            let trimmed = tag.trim();
            if trimmed.is_empty() {
                continue;
            }
            if trimmed == primary || trimmed.to_ascii_lowercase() == primary_lower {
                continue;
            }
            if !out.iter().any(|existing: &String| existing == trimmed) {
                out.push(trimmed.to_string());
            }
        }
        out
    }

    /// Resolved badge colors honoring tag-defined colors from `effective_policy` when available,
    /// falling back to the 4-tier `SensitivityLevel` palette.
    pub fn badge_colors(&self) -> BadgeColors {
        let fallback = self.level.badge_colors();
        if let Some(policy) = &self.effective_policy
            && let Some(bg) = policy.primary_badge_rgb()
        {
            return BadgeColors {
                bg,
                text: policy.primary_badge_text_rgb().unwrap_or(Rgb::WHITE),
                border: bg,
            };
        }
        fallback
    }

    /// Normalized `[r, g, b]` in `0.0..=1.0` for PDF drawing operators, honoring tag-defined colors.
    pub fn pdf_rgb(&self) -> [f32; 3] {
        let c = self.badge_colors().bg.0;
        [
            ((c >> 16) & 0xFF) as f32 / 255.0,
            ((c >> 8) & 0xFF) as f32 / 255.0,
            (c & 0xFF) as f32 / 255.0,
        ]
    }

    /// Compute the recommended filename with the active tag's `filename_prefix` (e.g. `【機２】...`),
    /// if any tag in the resolved policy defines one.
    pub fn suggested_filename(&self, filename: &str) -> Option<String> {
        let prefix = self
            .effective_policy
            .as_ref()
            .and_then(|p| p.filename_prefix.clone())
            .or_else(|| {
                ClassificationTaxonomy::builtin_default()
                    .resolve_tags(&self.effective_tag_inputs())
                    .filename_prefix
            })?;
        Some(apply_filename_prefix(filename, &prefix))
    }

    pub fn requires_dlp_guard(&self) -> bool {
        if self.level.requires_dlp_guard() {
            return true;
        }
        if let Some(policy) = &self.effective_policy {
            return policy.block_external_ai;
        }
        ClassificationTaxonomy::builtin_default()
            .resolve_tags(&self.effective_tag_inputs())
            .block_external_ai
    }

    fn uses_japanese_copy(&self) -> bool {
        !self.display_name.is_ascii()
            || self.tags.iter().any(|t| !t.is_ascii())
            || self.distribution_scope.as_deref().is_some_and(|s| !s.is_ascii())
            || self.distribution_purpose.as_deref().is_some_and(|s| !s.is_ascii())
            || self.handling_notice.as_deref().is_some_and(|s| !s.is_ascii())
            || self.owner.as_deref().is_some_and(|s| !s.is_ascii())
            || self.contact.as_deref().is_some_and(|s| !s.is_ascii())
    }

    /// Concise badge text suitable for slide corner pills (e.g. `"社外秘"`, `"機密性2"`, or `"CONFIDENTIAL"`).
    pub fn format_badge_text(&self) -> String {
        let name = self.display_name.trim();
        if name.is_empty() {
            self.level.default_display_name().to_string()
        } else {
            name.to_string()
        }
    }

    /// Compact secondary tags / distribution scope / purpose / notice / owner line suitable
    /// for slide footers or subtitles.
    pub fn format_scope_purpose_line(&self) -> Option<String> {
        let jp = self.uses_japanese_copy();
        let mut parts = Vec::new();
        let secondary = self.secondary_tags();
        if !secondary.is_empty() {
            parts.push(
                secondary
                    .iter()
                    .map(|t| format!("[{t}]"))
                    .collect::<Vec<_>>()
                    .join(" "),
            );
        }
        if let Some(scope) = self.distribution_scope.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            parts.push(if jp {
                format!("配布範囲: {scope}")
            } else {
                format!("Scope: {scope}")
            });
        }
        if let Some(purpose) = self.distribution_purpose.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            parts.push(if jp {
                format!("目的: {purpose}")
            } else {
                format!("Purpose: {purpose}")
            });
        }
        if let Some(notice) = self.handling_notice.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            parts.push(notice.to_string());
        }
        let owner_clean = self.owner.as_deref().map(str::trim).filter(|s| !s.is_empty());
        let contact_clean = self.contact.as_deref().map(str::trim).filter(|s| !s.is_empty());
        match (owner_clean, contact_clean) {
            (Some(owner), Some(contact)) => parts.push(if jp {
                format!("管理: {owner} ({contact})")
            } else {
                format!("Owner: {owner} ({contact})")
            }),
            (Some(owner), None) => parts.push(if jp {
                format!("管理: {owner}")
            } else {
                format!("Owner: {owner}")
            }),
            (None, Some(contact)) => parts.push(if jp {
                format!("連絡先: {contact}")
            } else {
                format!("Contact: {contact}")
            }),
            (None, None) => {}
        }
        if let Some(until) = self.valid_until.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            parts.push(if jp {
                format!("有効期限: {until}")
            } else {
                format!("Valid until: {until}")
            });
        }
        if parts.is_empty() {
            None
        } else {
            Some(parts.join(if jp { " ｜ " } else { " | " }))
        }
    }

    /// Full single-line classification banner suitable for document headers/footers.
    pub fn format_banner_text(&self) -> String {
        let badge = self.format_badge_text();
        match self.format_scope_purpose_line() {
            Some(detail) => format!("[{badge}] {detail}"),
            None => format!("[{badge}]"),
        }
    }

    /// ASCII-safe banner text for PDF Type1 overlay streams (full Unicode stays in `/Info`).
    pub fn format_ascii_banner_text(&self) -> String {
        let badge_ascii = ascii_printable(&self.format_badge_text());
        let head = if !badge_ascii.is_empty() && self.format_badge_text().is_ascii() {
            format!("[{badge_ascii}]")
        } else {
            format!("[{}]", self.level.ascii_tag())
        };
        let mut parts = vec![head];
        let secondary_ascii: Vec<String> = self
            .secondary_tags()
            .into_iter()
            .filter_map(|t| {
                let clean = ascii_printable(&t);
                (!clean.is_empty()).then(|| format!("[{clean}]"))
            })
            .collect();
        if !secondary_ascii.is_empty() {
            parts.push(secondary_ascii.join(" "));
        }
        if let Some(scope) = self.distribution_scope.as_deref() {
            let clean = ascii_printable(scope);
            if !clean.is_empty() {
                parts.push(format!("Scope: {clean}"));
            }
        }
        if let Some(purpose) = self.distribution_purpose.as_deref() {
            let clean = ascii_printable(purpose);
            if !clean.is_empty() {
                parts.push(format!("Purpose: {clean}"));
            }
        }
        if let Some(notice) = self.handling_notice.as_deref() {
            let clean = ascii_printable(notice);
            if !clean.is_empty() {
                parts.push(clean);
            }
        }
        if let Some(owner) = self.owner.as_deref() {
            let clean = ascii_printable(owner);
            if !clean.is_empty() {
                parts.push(format!("Owner: {clean}"));
            }
        }
        if let Some(contact) = self.contact.as_deref() {
            let clean = ascii_printable(contact);
            if !clean.is_empty() {
                parts.push(format!("Contact: {clean}"));
            }
        }
        parts.join(" | ")
    }

    /// Expand template placeholders (`{sensitivity}`, `{sensitivity_level}`, `{profile}`,
    /// `{tags}`, `{classification_tags}`, `{restriction_tags}`, `{filename_prefix}`,
    /// `{distribution_scope}`, `{distribution_purpose}`, `{handling_notice}`,
    /// `{owner}`, `{contact}`, `{valid_until}`, `{classification_banner}`) in a header/footer template string.
    pub fn expand_template(&self, template: &str) -> String {
        let scope = self.distribution_scope.as_deref().unwrap_or("");
        let purpose = self.distribution_purpose.as_deref().unwrap_or("");
        let notice = self.handling_notice.as_deref().unwrap_or("");
        let owner = self.owner.as_deref().unwrap_or("");
        let contact = self.contact.as_deref().unwrap_or("");
        let valid_until = self.valid_until.as_deref().unwrap_or("");
        let profile = self.profile.as_deref().unwrap_or("");
        let tags_joined = if !self.tags.is_empty() {
            self.tags.join(", ")
        } else {
            self.format_badge_text()
        };
        let restriction_tags = self
            .effective_policy
            .as_ref()
            .map(|p| {
                p.resolved_tags
                    .iter()
                    .filter(|t| t.category == TagCategory::Restriction)
                    .map(|t| t.label.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .unwrap_or_default();
        let filename_prefix = self
            .effective_policy
            .as_ref()
            .and_then(|p| p.filename_prefix.as_deref())
            .unwrap_or("");
        let banner = self.format_banner_text();
        template
            .replace("{classification_banner}", &banner)
            .replace("{classification_tags}", &tags_joined)
            .replace("{restriction_tags}", &restriction_tags)
            .replace("{filename_prefix}", filename_prefix)
            .replace("{sensitivity_level}", self.level.as_str())
            .replace("{sensitivity}", &self.format_badge_text())
            .replace("{profile}", profile)
            .replace("{tags}", &tags_joined)
            .replace("{distribution_scope}", scope)
            .replace("{distribution_purpose}", purpose)
            .replace("{handling_notice}", notice)
            .replace("{owner}", owner)
            .replace("{contact}", contact)
            .replace("{valid_until}", valid_until)
    }

    /// Produce `(key, value)` pairs for OOXML `docProps/custom.xml` and PDF `/Info`.
    pub fn to_info_entries(&self) -> Vec<(String, String)> {
        let mut entries = vec![
            (PROP_SENSITIVITY.to_string(), self.format_badge_text()),
            (PROP_LEVEL.to_string(), self.level.as_str().to_string()),
        ];
        if let Some(v) = self.profile.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            entries.push((PROP_PROFILE.to_string(), v.to_string()));
        }
        let clean_tags: Vec<&str> = self
            .tags
            .iter()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .collect();
        if !clean_tags.is_empty() {
            entries.push((PROP_TAGS.to_string(), clean_tags.join(", ")));
        }
        if let Some(v) = self.distribution_scope.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            entries.push((PROP_DISTRIBUTION_SCOPE.to_string(), v.to_string()));
        }
        if let Some(v) = self.distribution_purpose.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            entries.push((PROP_DISTRIBUTION_PURPOSE.to_string(), v.to_string()));
        }
        if let Some(v) = self.handling_notice.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            entries.push((PROP_HANDLING_NOTICE.to_string(), v.to_string()));
        }
        if let Some(v) = self.owner.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            entries.push((PROP_OWNER.to_string(), v.to_string()));
        }
        if let Some(v) = self.contact.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            entries.push((PROP_CONTACT.to_string(), v.to_string()));
        }
        if let Some(v) = self.valid_until.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            entries.push((PROP_VALID_UNTIL.to_string(), v.to_string()));
        }
        entries
    }

    /// Idempotently write this classification label into [`DocProperties::custom`],
    /// replacing any previous Sorane classification properties while preserving unrelated properties.
    pub fn apply_to_doc_properties(&self, props: &mut DocProperties) {
        props.custom.retain(|p| !is_sorane_managed_property(&p.name));
        for (name, val) in self.to_info_entries() {
            props.custom.push(CustomProperty {
                name,
                value: CustomPropertyValue::Text(val),
            });
        }
    }

    /// Remove all Sorane-managed classification properties from [`DocProperties::custom`]
    /// while preserving unrelated properties and Microsoft Purview `MSIP_Label_*` entries.
    /// Returns `true` if any property was removed.
    pub fn remove_from_doc_properties(props: &mut DocProperties) -> bool {
        let before = props.custom.len();
        props.custom.retain(|p| !is_sorane_managed_property(&p.name));
        props.custom.len() != before
    }

    /// Extract a [`SensitivityLabel`] from an in-memory [`DocProperties`].
    pub fn from_doc_properties(props: &DocProperties) -> Option<Self> {
        let mut map = BTreeMap::new();
        for p in &props.custom {
            let val = match &p.value {
                CustomPropertyValue::Text(s)
                | CustomPropertyValue::Number(s)
                | CustomPropertyValue::DateTime(s) => s.trim().to_string(),
                CustomPropertyValue::Bool(b) => b.to_string(),
            };
            if !val.is_empty() {
                map.insert(p.name.clone(), val);
            }
        }
        extract_from_property_map(
            &map,
            SensitivityLabelSource::MicrosoftPurview,
            SensitivityLabelSource::CustomProperty,
        )
    }
}

fn ascii_printable(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_ascii_graphic() || c == ' ' { c } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn is_sorane_managed_property(name: &str) -> bool {
    let trimmed = name.trim();
    ALL_SORANE_PROPERTY_NAMES
        .iter()
        .any(|k| k.eq_ignore_ascii_case(trimmed))
        || matches!(
            trimmed.to_ascii_lowercase().replace('-', "_").as_str(),
            "confidentiality"
                | "classification"
                | "security_classification"
                | "securityclassification"
                | "classification_profile"
                | "classification_tags"
                | "handling_tags"
                | "restriction_tags"
                | "classification_contact"
                | "distribution_scope"
                | "distribution_purpose"
                | "handling_notice"
        )
        || matches!(
            trimmed,
            "機密区分"
                | "秘密度"
                | "機密レベル"
                | "分類"
                | "格付"
                | "取扱制限"
                | "配布範囲"
                | "配布目的"
                | "取扱注意"
                | "連絡先"
        )
}

/// Return `true` if `name` is a sensitivity / classification / distribution-handling
/// property (Microsoft Purview `MSIP_Label_*`, Sorane properties, or standard/JP aliases)
/// that should be preserved when `SanitizeOptions::preserve_sensitivity_metadata` is enabled.
pub fn is_sensitivity_property_name(name: &str) -> bool {
    let trimmed = name.trim();
    trimmed.starts_with("MSIP_Label_") || is_sorane_managed_property(trimmed)
}

/// Reason why automatic external AI transmission is blocked by DLP policy.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub enum AiDlpReason {
    PasswordProtected,
    SensitivityLabel {
        level: SensitivityLevel,
        display_name: String,
    },
    PasswordAndSensitivity {
        level: SensitivityLevel,
        display_name: String,
    },
}

/// Result of evaluating whether a document may be sent to an external AI assistant.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum AiDlpVerdict {
    Allowed,
    Blocked(AiDlpReason),
}

impl AiDlpVerdict {
    pub fn is_blocked(&self) -> bool {
        matches!(self, Self::Blocked(_))
    }
}

/// Shared DLP decision function used by desktop shell, web, and doc-service.
///
/// By default, password-protected documents and documents carrying a
/// `Confidential` or `Restricted` sensitivity label are blocked from being
/// dispatched to external AI models until the user explicitly enables a
/// per-document session override.
pub fn evaluate_ai_dlp(
    is_password_protected: bool,
    label: Option<&SensitivityLabel>,
    allow_override: bool,
) -> AiDlpVerdict {
    if allow_override {
        return AiDlpVerdict::Allowed;
    }
    let sensitive = label.filter(|l| l.requires_dlp_guard());
    match (is_password_protected, sensitive) {
        (false, None) => AiDlpVerdict::Allowed,
        (true, None) => AiDlpVerdict::Blocked(AiDlpReason::PasswordProtected),
        (false, Some(l)) => AiDlpVerdict::Blocked(AiDlpReason::SensitivityLabel {
            level: l.level,
            display_name: l.display_name.clone(),
        }),
        (true, Some(l)) => AiDlpVerdict::Blocked(AiDlpReason::PasswordAndSensitivity {
            level: l.level,
            display_name: l.display_name.clone(),
        }),
    }
}

/// Classify a human-readable label string (English or Japanese) into a [`SensitivityLevel`].
pub fn classify_label_name(name: &str) -> SensitivityLevel {
    let trimmed = name.trim();
    if let Some(level) = ClassificationTaxonomy::builtin_default()
        .find_tag(trimmed)
        .and_then(|t| t.sensitivity_level)
    {
        return level;
    }
    let lower = trimmed.to_ascii_lowercase();

    // TLP (Traffic Light Protocol) conventions
    if lower.contains("tlp:red") {
        return SensitivityLevel::Restricted;
    }
    if lower.contains("tlp:amber") {
        return SensitivityLevel::Confidential;
    }
    if lower.contains("tlp:green") {
        return SensitivityLevel::Internal;
    }
    if lower.contains("tlp:clear") || lower.contains("tlp:white") {
        return SensitivityLevel::Public;
    }

    // Restricted / Highly Confidential (check before Confidential since "highly confidential" contains "confidential").
    if lower.contains("highly confidential")
        || lower.contains("top secret")
        || lower.contains("strictly confidential")
        || lower.contains("restricted")
        || lower.contains("secret")
        || trimmed.contains("極秘")
        || trimmed.contains("厳秘")
        || trimmed.contains("機密")
        || trimmed == "秘"
    {
        return SensitivityLevel::Restricted;
    }

    // Confidential
    if lower.contains("confidential")
        || lower.contains("private")
        || lower.contains("sensitive")
        || trimmed.contains("社外秘")
        || trimmed.contains("関係者限り")
        || trimmed.contains("取扱注意")
        || trimmed.contains("部外秘")
    {
        return SensitivityLevel::Confidential;
    }

    // Internal
    if lower.contains("internal")
        || lower.contains("general")
        || lower.contains("company")
        || trimmed.contains("社内")
        || trimmed.contains("庁内")
        || trimmed.contains("組織内")
    {
        return SensitivityLevel::Internal;
    }

    // Public
    if lower.contains("public")
        || lower.contains("non-business")
        || trimmed.contains("公開")
    {
        return SensitivityLevel::Public;
    }

    // Unknown custom labels default conservatively to Internal unless clearly marked.
    SensitivityLevel::Internal
}

/// Inspect an unencrypted OOXML package (`.docx`, `.xlsx`, `.pptx`) for
/// Microsoft Purview (`MSIP_Label_*`) or generic custom sensitivity labels.
pub fn inspect_ooxml_sensitivity(bytes: &[u8]) -> Result<Option<SensitivityLabel>, String> {
    let pkg = Package::open(bytes.to_vec()).map_err(|e| e.to_string())?;
    inspect_ooxml_package_sensitivity(&pkg)
}

/// Inspect an already-opened OOXML [`Package`] for sensitivity labels.
pub fn inspect_ooxml_package_sensitivity(pkg: &Package) -> Result<Option<SensitivityLabel>, String> {
    if pkg.contains("docProps/custom.xml")
        && let Ok(doc) = pkg.xml("docProps/custom.xml")
        && let Some(root) = doc.root_element()
    {
        let mut props: BTreeMap<String, String> = BTreeMap::new();
        for prop in doc.children_named(root, "property") {
            if let Some(name) = doc.attr(prop, "name") {
                let value = doc.text(prop).trim().to_string();
                if !value.is_empty() {
                    props.insert(name.to_string(), value);
                }
            }
        }
        if let Some(label) = extract_from_property_map(&props, SensitivityLabelSource::MicrosoftPurview, SensitivityLabelSource::CustomProperty) {
            return Ok(Some(label));
        }
    }

    // Fallback: check docProps/core.xml <cp:category> for explicit confidentiality terms.
    if pkg.contains("docProps/core.xml")
        && let Ok(doc) = pkg.xml("docProps/core.xml")
        && let Some(root) = doc.root_element()
        && let Some(cat_node) = doc.children_named(root, "category").next()
    {
        let cat = doc.text(cat_node).trim().to_string();
        if !cat.is_empty() && is_explicit_classification_text(&cat) {
            return Ok(Some(SensitivityLabel {
                level: classify_label_name(&cat),
                display_name: cat,
                profile: None,
                tags: Vec::new(),
                distribution_scope: None,
                distribution_purpose: None,
                handling_notice: None,
                owner: None,
                contact: None,
                valid_until: None,
                label_id: None,
                site_id: None,
                set_date: None,
                source: SensitivityLabelSource::CustomProperty,
                effective_policy: None,
            }));
        }
    }

    Ok(None)
}

fn is_explicit_classification_text(s: &str) -> bool {
    if ClassificationTaxonomy::builtin_default().find_tag(s).is_some() {
        return true;
    }
    let lower = s.to_ascii_lowercase();
    lower.contains("confidential")
        || lower.contains("restricted")
        || lower.contains("secret")
        || lower.contains("internal")
        || lower.contains("tlp:")
        || s.contains("社外秘")
        || s.contains("極秘")
        || s.contains("厳秘")
        || s.contains("機密")
        || s.contains("関係者限り")
        || s.contains("部外秘")
        || s.contains("社内限り")
}

/// Split a tag string (YAML flow array `[a, b]` or comma/Japanese-comma/semicolon list) into clean tokens.
pub fn parse_tag_list(raw: &str) -> Vec<String> {
    let trimmed = raw.trim();
    let inner = trimmed
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(trimmed);
    let mut out = Vec::new();
    for piece in inner.split([',', '、', ';', '；']) {
        let token = piece.trim().trim_matches(['"', '\'']).trim();
        if !token.is_empty() && !out.iter().any(|existing: &String| existing == token) {
            out.push(token.to_string());
        }
    }
    out
}

#[derive(Default)]
struct PurviewAccumulator {
    enabled: Option<bool>,
    name: Option<String>,
    site_id: Option<String>,
    set_date: Option<String>,
}

fn find_prop_value(props: &BTreeMap<String, String>, ascii_keys: &[&str], jp_keys: &[&str]) -> Option<String> {
    for (k, v) in props {
        let trimmed = k.trim();
        let norm = trimmed.to_ascii_lowercase().replace('-', "_");
        if (ascii_keys.iter().any(|&a| norm == a) || jp_keys.contains(&trimmed))
            && !v.trim().is_empty()
        {
            return Some(v.trim().to_string());
        }
    }
    None
}

fn collect_prop_tags(props: &BTreeMap<String, String>) -> Vec<String> {
    const PRIMARY_ASCII: &[&str] = &[
        "sorane_classificationtags",
        "sorane_classification_tags",
        "classification_tags",
    ];
    const PRIMARY_JP: &[&str] = &["格付"];
    const RESTRICTION_ASCII: &[&str] = &["handling_tags", "restriction_tags"];
    const RESTRICTION_JP: &[&str] = &["取扱制限"];

    let mut out = Vec::new();
    let mut push_matching = |ascii_keys: &[&str], jp_keys: &[&str]| {
        for (k, v) in props {
            let trimmed = k.trim();
            let norm = trimmed.to_ascii_lowercase().replace('-', "_");
            if ascii_keys.iter().any(|&a| norm == a) || jp_keys.contains(&trimmed) {
                for tag in parse_tag_list(v) {
                    if !out.iter().any(|existing: &String| existing == &tag) {
                        out.push(tag);
                    }
                }
            }
        }
    };
    push_matching(PRIMARY_ASCII, PRIMARY_JP);
    push_matching(RESTRICTION_ASCII, RESTRICTION_JP);
    if let Some(tlp_val) = find_prop_value(props, &["tlp", "sorane_tlp"], &[]) {
        for raw in parse_tag_list(&tlp_val) {
            let norm = raw.trim().to_ascii_uppercase().replace('_', "-");
            let canonical = match norm.as_str() {
                "RED" | "TLP:RED" | "TLP-RED" => "TLP:RED".to_string(),
                "AMBER+STRICT" | "AMBER-STRICT" | "TLP:AMBER+STRICT" | "TLP-AMBER-STRICT" => {
                    "TLP:AMBER+STRICT".to_string()
                }
                "AMBER" | "TLP:AMBER" | "TLP-AMBER" => "TLP:AMBER".to_string(),
                "GREEN" | "TLP:GREEN" | "TLP-GREEN" => "TLP:GREEN".to_string(),
                "CLEAR" | "WHITE" | "TLP:CLEAR" | "TLP:WHITE" | "TLP-CLEAR" | "TLP-WHITE" => {
                    "TLP:CLEAR".to_string()
                }
                _ => raw,
            };
            if !out.iter().any(|existing: &String| existing.eq_ignore_ascii_case(&canonical)) {
                out.push(canonical);
            }
        }
    }
    out
}

fn extract_from_property_map(
    props: &BTreeMap<String, String>,
    purview_source: SensitivityLabelSource,
    custom_source: SensitivityLabelSource,
) -> Option<SensitivityLabel> {
    let mut profile = find_prop_value(
        props,
        &[
            "sorane_classificationprofile",
            "sorane_classification_profile",
            "classification_profile",
        ],
        &[],
    );
    if profile.is_none() && find_prop_value(props, &["tlp", "sorane_tlp"], &[]).is_some() {
        profile = Some("tlp".to_string());
    }
    let tags = collect_prop_tags(props);
    let distribution_scope = find_prop_value(
        props,
        &["sorane_distributionscope", "sorane_distribution_scope", "distribution_scope", "scope", "audience"],
        &["配布範囲", "配布先", "共有範囲"],
    );
    let distribution_purpose = find_prop_value(
        props,
        &["sorane_distributionpurpose", "sorane_distribution_purpose", "distribution_purpose", "purpose"],
        &["配布目的", "利用目的", "目的"],
    );
    let handling_notice = find_prop_value(
        props,
        &["sorane_handlingnotice", "sorane_handling_notice", "handling_notice", "handling"],
        &["取扱注意", "取扱条件", "注意事項"],
    );
    let owner = find_prop_value(
        props,
        &["sorane_owner", "classification_owner", "label_owner", "owner"],
        &["管理部門", "文書管理部門", "担当課", "所管課", "所属"],
    );
    let contact = find_prop_value(
        props,
        &["sorane_contact", "classification_contact", "contact"],
        &["連絡先", "問合せ先"],
    );
    let valid_until = find_prop_value(
        props,
        &["sorane_validuntil", "sorane_valid_until", "valid_until", "expires"],
        &["有効期限", "保管期限"],
    );
    let explicit_level = find_prop_value(
        props,
        &["sorane_sensitivitylevel", "sorane_sensitivity_level", "sensitivity_level"],
        &[],
    )
    .and_then(|v| SensitivityLevel::parse_exact(&v));

    let taxonomy = profile
        .as_deref()
        .and_then(builtin_profile)
        .unwrap_or_else(ClassificationTaxonomy::builtin_default);

    // 1. Parse Microsoft Purview / MIP labels: `MSIP_Label_<guid>_<Field>`
    let mut purview_by_guid: BTreeMap<String, PurviewAccumulator> = BTreeMap::new();
    for (k, v) in props {
        if let Some(rest) = k.strip_prefix("MSIP_Label_")
            && let Some((guid, field)) = rest.rsplit_once('_')
            && !guid.is_empty()
        {
            let entry = purview_by_guid.entry(guid.to_string()).or_default();
            match field {
                "Enabled" => entry.enabled = Some(v.eq_ignore_ascii_case("true")),
                "Name" => entry.name = Some(v.clone()),
                "SiteId" => entry.site_id = Some(v.clone()),
                "SetDate" => entry.set_date = Some(v.clone()),
                _ => {}
            }
        }
    }

    // Pick highest-sensitivity enabled Purview label.
    let mut best_purview: Option<SensitivityLabel> = None;
    for (guid, acc) in purview_by_guid {
        if acc.enabled == Some(false) {
            continue;
        }
        let Some(name) = acc.name else { continue };
        let mut candidate = SensitivityLabel {
            level: classify_label_name(&name),
            display_name: name,
            profile: profile.clone(),
            tags: tags.clone(),
            distribution_scope: distribution_scope.clone(),
            distribution_purpose: distribution_purpose.clone(),
            handling_notice: handling_notice.clone(),
            owner: owner.clone(),
            contact: contact.clone(),
            valid_until: valid_until.clone(),
            label_id: Some(guid),
            site_id: acc.site_id,
            set_date: acc.set_date,
            source: purview_source,
            effective_policy: None,
        };
        if !candidate.tags.is_empty() || candidate.profile.is_some() {
            candidate.effective_policy = Some(candidate.evaluate_policy(&taxonomy));
        }
        if best_purview.as_ref().is_none_or(|b| candidate.level > b.level) {
            best_purview = Some(candidate);
        }
    }
    if best_purview.is_some() {
        return best_purview;
    }

    // 2. Generic custom properties (case-insensitive English + Japanese keys).
    for (k, v) in props {
        let kl = k.trim().to_ascii_lowercase().replace('-', "_");
        let is_label_key = matches!(
            kl.as_str(),
            "sensitivity"
                | "confidentiality"
                | "classification"
                | "security_classification"
                | "securityclassification"
        ) || matches!(k.trim(), "機密区分" | "秘密度" | "機密レベル" | "分類");
        if is_label_key && !v.trim().is_empty() {
            let trimmed = v.trim().to_string();
            let mut label = SensitivityLabel {
                level: explicit_level.unwrap_or_else(|| classify_label_name(&trimmed)),
                display_name: trimmed,
                profile,
                tags,
                distribution_scope,
                distribution_purpose,
                handling_notice,
                owner,
                contact,
                valid_until,
                label_id: None,
                site_id: None,
                set_date: None,
                source: custom_source,
                effective_policy: None,
            };
            if !label.tags.is_empty() || label.profile.is_some() {
                let summary = label.evaluate_policy(&taxonomy);
                if explicit_level.is_none()
                    && let Some(lvl) = summary.highest_level
                {
                    label.level = lvl;
                }
                label.effective_policy = Some(summary);
            }
            return Some(label);
        }
    }

    // 3. Tag-only classification (`classification_tags` / `格付` / `取扱制限`).
    if !tags.is_empty() {
        let mut label = SensitivityLabel::from_tags(tags, profile.as_deref(), Some(&taxonomy));
        if let Some(lvl) = explicit_level {
            label.level = lvl;
        }
        label.distribution_scope = distribution_scope;
        label.distribution_purpose = distribution_purpose;
        label.handling_notice = handling_notice;
        label.owner = owner;
        label.contact = contact;
        label.valid_until = valid_until;
        label.source = custom_source;
        return Some(label);
    }

    // 4. Explicit Sorane_SensitivityLevel or distribution_scope/purpose alone.
    if explicit_level.is_some() || distribution_scope.is_some() || distribution_purpose.is_some() {
        let inferred_level = explicit_level.unwrap_or_else(|| {
            distribution_scope
                .as_deref()
                .map(classify_label_name)
                .unwrap_or(SensitivityLevel::Internal)
        });
        let display_name = inferred_level.default_display_name().to_string();
        return Some(SensitivityLabel {
            level: inferred_level,
            display_name,
            profile,
            tags,
            distribution_scope,
            distribution_purpose,
            handling_notice,
            owner,
            contact,
            valid_until,
            label_id: None,
            site_id: None,
            set_date: None,
            source: custom_source,
            effective_policy: None,
        });
    }

    None
}

/// Parsed classification & template placement directives extracted from YAML frontmatter.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FrontmatterClassification {
    pub label: Option<SensitivityLabel>,
    pub placement: Option<LabelPlacement>,
    pub show_on_cover: Option<bool>,
}

/// Parse classification label and visual placement options from raw YAML frontmatter body
/// (without the leading/trailing `---` delimiters).
pub fn parse_frontmatter_classification(fm: &str) -> FrontmatterClassification {
    let mut props = BTreeMap::new();
    let mut placement = None;
    let mut show_on_cover = None;
    let mut current_list_key: Option<String> = None;
    let mut current_list_items: Vec<String> = Vec::new();

    let flush_list = |key: &mut Option<String>,
                      items: &mut Vec<String>,
                      props: &mut BTreeMap<String, String>| {
        if let Some(k) = key.take()
            && !items.is_empty()
        {
            props.insert(k, items.join(", "));
        }
        items.clear();
    };

    for line in fm.lines() {
        let line_trimmed = line.trim();
        if line_trimmed.is_empty() || line_trimmed.starts_with('#') {
            continue;
        }
        if line_trimmed == "---" || line_trimmed == "..." {
            break;
        }
        if line.starts_with(' ') || line.starts_with('\t') {
            if current_list_key.is_some()
                && let Some(item) = line_trimmed.strip_prefix('-')
            {
                let clean = item.trim().trim_matches(['"', '\'']).trim();
                if !clean.is_empty() {
                    current_list_items.push(clean.to_string());
                }
            }
            continue;
        }
        flush_list(&mut current_list_key, &mut current_list_items, &mut props);
        if let Some((k, v)) = line_trimmed.split_once(':') {
            let key = k.trim();
            let raw_val = v.trim();
            if key.is_empty() {
                continue;
            }
            if raw_val.is_empty() {
                current_list_key = Some(key.to_string());
                continue;
            }
            let val = raw_val.trim_matches(['"', '\'']).trim();
            if val.is_empty() {
                continue;
            }
            let norm = key.to_ascii_lowercase().replace('-', "_");
            match norm.as_str() {
                "label_placement" | "classification_placement" => {
                    placement = LabelPlacement::parse(val);
                }
                "label_on_cover" | "classification_on_cover" | "show_label_on_cover" => {
                    show_on_cover = Some(matches!(
                        val.to_ascii_lowercase().as_str(),
                        "true" | "yes" | "on" | "1"
                    ));
                }
                _ => {
                    props.insert(key.to_string(), val.to_string());
                }
            }
        }
    }
    flush_list(&mut current_list_key, &mut current_list_items, &mut props);
    let label = extract_from_property_map(
        &props,
        SensitivityLabelSource::MarkdownFrontmatter,
        SensitivityLabelSource::MarkdownFrontmatter,
    );
    FrontmatterClassification {
        label,
        placement,
        show_on_cover,
    }
}

/// Inspect Markdown YAML frontmatter (`--- ... ---`) for sensitivity classification keys.
pub fn inspect_markdown_sensitivity(text: &str) -> Option<SensitivityLabel> {
    let trimmed = text.strip_prefix('\u{feff}').unwrap_or(text);
    let rest = trimmed
        .strip_prefix("---\n")
        .or_else(|| trimmed.strip_prefix("---\r\n"))?;
    parse_frontmatter_classification(rest).label
}

/// Inspect a PDF's `/Info` dictionary and unencrypted XMP `/Metadata` stream for
/// Microsoft Purview or custom sensitivity labels.
pub fn inspect_pdf_sensitivity(bytes: &[u8]) -> Result<Option<SensitivityLabel>, String> {
    let mut container = PdfContainer::from_bytes(bytes.to_vec()).map_err(|e| e.to_string())?;
    let latest = container.revisions()[container.latest_revision_index()].trailer.clone();
    let mut props = BTreeMap::new();

    if let Some(info_ref) = latest.get(b"Info").cloned()
        && let Ok(info_obj) = container.deref(&info_ref)
        && let Some(info_dict) = info_obj.as_dict()
    {
        for (k, v) in info_dict.entries() {
            if let CosObj::Str(s) = v {
                let key = String::from_utf8_lossy(k).into_owned();
                let val = decode_pdf_text_string(s.as_bytes());
                if !val.trim().is_empty() {
                    props.insert(key, val.trim().to_string());
                }
            }
        }
    }

    if let Some(label) = extract_from_property_map(
        &props,
        SensitivityLabelSource::MicrosoftPurview,
        SensitivityLabelSource::PdfMetadata,
    ) {
        return Ok(Some(label));
    }

    // Fallback: inspect PDF /Info Keywords or Subject for explicit classification tags.
    for key in ["Keywords", "Subject"] {
        if let Some(val) = props.get(key)
            && is_explicit_classification_text(val)
        {
            return Ok(Some(SensitivityLabel {
                level: classify_label_name(val),
                display_name: val.clone(),
                profile: None,
                tags: Vec::new(),
                distribution_scope: None,
                distribution_purpose: None,
                handling_notice: None,
                owner: None,
                contact: None,
                valid_until: None,
                label_id: None,
                site_id: None,
                set_date: None,
                source: SensitivityLabelSource::PdfMetadata,
                effective_policy: None,
            }));
        }
    }

    // Fallback: inspect XMP /Metadata stream on /Root for MSIP_Label_* attributes/elements.
    if let Some(root_ref) = latest.get(b"Root").cloned()
        && let Ok(root_obj) = container.deref(&root_ref)
        && let Some(root_dict) = root_obj.as_dict()
        && let Some(meta_ref) = root_dict.get(b"Metadata").cloned()
        && let Ok(CosObj::Stream { dict, data }) = container.deref(&meta_ref)
        && let Ok(raw_xmp) = container.decode_stream(&dict, &data)
    {
        let xmp_str = String::from_utf8_lossy(&raw_xmp);
        if let Some(label) = inspect_xmp_sensitivity(&xmp_str) {
            return Ok(Some(label));
        }
    }

    Ok(None)
}

fn inspect_xmp_sensitivity(xmp: &str) -> Option<SensitivityLabel> {
    let doc = roxmltree::Document::parse(xmp).ok()?;
    let mut props = BTreeMap::new();
    for node in doc.descendants() {
        if !node.is_element() {
            continue;
        }
        let local = node.tag_name().name();
        if local.starts_with("MSIP_Label_")
            && let Some(text) = node.text()
            && !text.trim().is_empty()
        {
            props.insert(local.to_string(), text.trim().to_string());
        }
        for attr in node.attributes() {
            if attr.name().starts_with("MSIP_Label_") && !attr.value().trim().is_empty() {
                props.insert(attr.name().to_string(), attr.value().trim().to_string());
            }
        }
    }
    extract_from_property_map(
        &props,
        SensitivityLabelSource::MicrosoftPurview,
        SensitivityLabelSource::PdfMetadata,
    )
}

fn decode_pdf_text_string(bytes: &[u8]) -> String {
    if bytes.starts_with(&[0xFE, 0xFF]) {
        let units: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect();
        String::from_utf16_lossy(&units)
    } else if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        String::from_utf8_lossy(rest).into_owned()
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    }
}

/// Best-effort sensitivity label detector for arbitrary document bytes (OOXML, PDF, or Markdown).
pub fn inspect_bytes_sensitivity(bytes: &[u8], filename: Option<&str>) -> Option<SensitivityLabel> {
    if bytes.starts_with(b"PK\x03\x04") {
        return inspect_ooxml_sensitivity(bytes).ok().flatten();
    }
    if bytes.starts_with(b"%PDF-") {
        return inspect_pdf_sensitivity(bytes).ok().flatten();
    }
    let is_markdown = filename.is_some_and(|n| {
        let lower = n.to_ascii_lowercase();
        lower.ends_with(".md") || lower.ends_with(".markdown")
    });
    if (is_markdown || bytes.starts_with(b"---\n") || bytes.starts_with(b"---\r\n"))
        && let Ok(text) = std::str::from_utf8(bytes)
    {
        return inspect_markdown_sensitivity(text);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use ibis_ooxml::zip::{EntryMeta, Writer};

    fn ooxml_with_custom_xml(custom_xml: &str) -> Vec<u8> {
        let mut w = Writer::new();
        w.add(
            "[Content_Types].xml",
            EntryMeta::new(),
            br#"<?xml version="1.0" encoding="UTF-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="xml" ContentType="application/xml"/>
</Types>"#,
        )
        .unwrap();
        w.add("word/document.xml", EntryMeta::new(), b"<document/>").unwrap();
        w.add("docProps/custom.xml", EntryMeta::new(), custom_xml.as_bytes()).unwrap();
        w.finish().unwrap()
    }

    #[test]
    fn parses_microsoft_purview_msip_label_from_ooxml() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/custom-properties"
            xmlns:vt="http://schemas.openxmlformats.org/officeDocument/2006/docPropsVTypes">
  <property fmtid="{D5CDD505-2E9C-101B-9397-08002B2CF9AE}" pid="2" name="MSIP_Label_11111111-2222-3333-4444-555555555555_Enabled"><vt:lpwstr>true</vt:lpwstr></property>
  <property fmtid="{D5CDD505-2E9C-101B-9397-08002B2CF9AE}" pid="3" name="MSIP_Label_11111111-2222-3333-4444-555555555555_Name"><vt:lpwstr>Highly Confidential \ 社外秘</vt:lpwstr></property>
  <property fmtid="{D5CDD505-2E9C-101B-9397-08002B2CF9AE}" pid="4" name="MSIP_Label_11111111-2222-3333-4444-555555555555_SiteId"><vt:lpwstr>aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee</vt:lpwstr></property>
  <property fmtid="{D5CDD505-2E9C-101B-9397-08002B2CF9AE}" pid="5" name="MSIP_Label_11111111-2222-3333-4444-555555555555_SetDate"><vt:lpwstr>2026-12-01T00:00:00Z</vt:lpwstr></property>
</Properties>"#;
        let bytes = ooxml_with_custom_xml(xml);
        let label = inspect_ooxml_sensitivity(&bytes).unwrap().expect("label");
        assert_eq!(label.level, SensitivityLevel::Restricted);
        assert_eq!(label.source, SensitivityLabelSource::MicrosoftPurview);
        assert_eq!(label.label_id.as_deref(), Some("11111111-2222-3333-4444-555555555555"));
        assert_eq!(label.site_id.as_deref(), Some("aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee"));
        assert!(label.requires_dlp_guard());
    }

    #[test]
    fn parses_japanese_custom_property_and_markdown_frontmatter() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/custom-properties"
            xmlns:vt="http://schemas.openxmlformats.org/officeDocument/2006/docPropsVTypes">
  <property fmtid="{D5CDD505-2E9C-101B-9397-08002B2CF9AE}" pid="2" name="機密区分"><vt:lpwstr>社外秘</vt:lpwstr></property>
  <property fmtid="{D5CDD505-2E9C-101B-9397-08002B2CF9AE}" pid="3" name="Sorane_DistributionScope"><vt:lpwstr>経営会議メンバー限定</vt:lpwstr></property>
  <property fmtid="{D5CDD505-2E9C-101B-9397-08002B2CF9AE}" pid="4" name="Sorane_DistributionPurpose"><vt:lpwstr>第3四半期予算審議用</vt:lpwstr></property>
</Properties>"#;
        let label = inspect_ooxml_sensitivity(&ooxml_with_custom_xml(xml)).unwrap().unwrap();
        assert_eq!(label.level, SensitivityLevel::Confidential);
        assert_eq!(label.source, SensitivityLabelSource::CustomProperty);
        assert_eq!(label.distribution_scope.as_deref(), Some("経営会議メンバー限定"));
        assert_eq!(label.distribution_purpose.as_deref(), Some("第3四半期予算審議用"));
        assert_eq!(
            label.format_banner_text(),
            "[社外秘] 配布範囲: 経営会議メンバー限定 ｜ 目的: 第3四半期予算審議用"
        );

        let md = "---\ntitle: Board Memo\nsensitivity: \"関係者限り\"\ndistribution_scope: \"取締役会\"\ndistribution_purpose: \"議案審議\"\nhandling_notice: \"再配布禁止\"\nlabel_placement: header_and_footer\nlabel_on_cover: false\n---\n\n# Memo\n";
        let md_label = inspect_markdown_sensitivity(md).unwrap();
        assert_eq!(md_label.level, SensitivityLevel::Confidential);
        assert_eq!(md_label.display_name, "関係者限り");
        assert_eq!(md_label.distribution_scope.as_deref(), Some("取締役会"));
        assert_eq!(md_label.distribution_purpose.as_deref(), Some("議案審議"));
        assert_eq!(md_label.handling_notice.as_deref(), Some("再配布禁止"));
        assert_eq!(md_label.source, SensitivityLabelSource::MarkdownFrontmatter);

        let expanded = md_label.expand_template("[{sensitivity}] {distribution_scope} / {distribution_purpose} ({handling_notice})");
        assert_eq!(expanded, "[関係者限り] 取締役会 / 議案審議 (再配布禁止)");

        let parsed = parse_frontmatter_classification(md.strip_prefix("---\n").unwrap());
        assert_eq!(parsed.placement, Some(LabelPlacement::HeaderAndFooter));
        assert_eq!(parsed.show_on_cover, Some(false));
    }

    #[test]
    fn roundtrips_doc_properties_and_tlp_classification() {
        let mut label = SensitivityLabel::from_name("TLP:AMBER");
        label.distribution_scope = Some("Acme Security Team".to_string());
        label.distribution_purpose = Some("Incident Response".to_string());
        assert_eq!(label.level, SensitivityLevel::Confidential);
        assert_eq!(
            label.format_banner_text(),
            "[TLP:AMBER] Scope: Acme Security Team | Purpose: Incident Response"
        );

        let mut props = DocProperties::default();
        props.custom.push(CustomProperty {
            name: "ProjectCode".to_string(),
            value: CustomPropertyValue::Text("PRJ-42".to_string()),
        });
        label.apply_to_doc_properties(&mut props);
        assert!(props.custom.iter().any(|p| p.name == "ProjectCode"));
        let decoded = SensitivityLabel::from_doc_properties(&props).expect("decoded");
        assert_eq!(decoded.level, SensitivityLevel::Confidential);
        assert_eq!(decoded.display_name, "TLP:AMBER");
        assert_eq!(decoded.distribution_scope.as_deref(), Some("Acme Security Team"));
        assert_eq!(decoded.distribution_purpose.as_deref(), Some("Incident Response"));
    }

    #[test]
    fn evaluates_ai_dlp_guard_consistently() {
        let confidential = SensitivityLabel::from_name("社外秘");
        let internal = SensitivityLabel::from_name("社内限り");

        assert_eq!(evaluate_ai_dlp(false, None, false), AiDlpVerdict::Allowed);
        assert_eq!(evaluate_ai_dlp(false, Some(&internal), false), AiDlpVerdict::Allowed);
        assert!(evaluate_ai_dlp(true, None, false).is_blocked());
        assert!(evaluate_ai_dlp(false, Some(&confidential), false).is_blocked());
        assert_eq!(
            evaluate_ai_dlp(true, Some(&confidential), false),
            AiDlpVerdict::Blocked(AiDlpReason::PasswordAndSensitivity {
                level: SensitivityLevel::Confidential,
                display_name: "社外秘".to_string(),
            })
        );
        // Explicit per-document session override permits dispatch.
        assert_eq!(evaluate_ai_dlp(true, Some(&confidential), true), AiDlpVerdict::Allowed);
    }

    #[test]
    fn parses_nco_tags_block_list_and_japanese_keys() {
        assert_eq!(classify_label_name("機密性3"), SensitivityLevel::Restricted);
        assert_eq!(classify_label_name("機密性2"), SensitivityLevel::Confidential);
        assert_eq!(classify_label_name("機密性1"), SensitivityLevel::Public);
        assert_eq!(classify_label_name("機２"), SensitivityLevel::Confidential);

        let md = "\
---
title: システム整備計画
classification_profile: nco-gov
classification_tags:
  - 機密性2
  - 完全性2
  - 複製禁止
  - 暗号化必須
distribution_scope: 情報システム課限り
owner: 情報システム課
contact:内線 1234
---

# 計画
";
        // Also test space after colon for contact
        let md = md.replace("contact:内線 1234", "連絡先: 内線 1234");
        let label = inspect_markdown_sensitivity(&md).expect("nco label");
        assert_eq!(label.profile.as_deref(), Some("nco-gov"));
        assert_eq!(label.level, SensitivityLevel::Confidential);
        assert_eq!(label.display_name, "機密性2");
        assert_eq!(label.tags, vec!["機密性2", "完全性2", "複製禁止", "暗号化必須"]);
        assert_eq!(label.contact.as_deref(), Some("内線 1234"));
        assert!(label.requires_dlp_guard());

        let policy = label.effective_policy.as_ref().expect("policy");
        assert!(policy.block_external_ai);
        assert!(policy.require_encryption);
        assert!(policy.recommend_signature);
        assert_eq!(
            label.suggested_filename("整備計画.docx").as_deref(),
            Some("【機２】整備計画.docx")
        );
        assert!(label.format_banner_text().contains("[機密性2]"));
        assert!(label.format_banner_text().contains("[完全性2] [複製禁止] [暗号化必須]"));
        assert!(label.format_banner_text().contains("管理: 情報システム課 (内線 1234)"));
        assert_eq!(
            label.expand_template("{profile}|{tags}|{restriction_tags}|{filename_prefix}|{contact}"),
            "nco-gov|機密性2, 完全性2, 複製禁止, 暗号化必須|複製禁止, 暗号化必須|【機２】|内線 1234"
        );

        // Roundtrip through DocProperties.
        let mut props = DocProperties::default();
        label.apply_to_doc_properties(&mut props);
        let decoded = SensitivityLabel::from_doc_properties(&props).expect("decoded");
        assert_eq!(decoded.profile.as_deref(), Some("nco-gov"));
        assert_eq!(decoded.tags, label.tags);
        assert_eq!(decoded.contact.as_deref(), Some("内線 1234"));

        // Combined Japanese keys `格付` + `取扱制限`.
        let jp_md = "---\n格付: [機密性2, 可用性2]\n取扱制限: [持出禁止, 読後廃棄]\n---\n# 文書\n";
        let jp_label = inspect_markdown_sensitivity(jp_md).expect("jp label");
        assert_eq!(jp_label.display_name, "機密性2");
        assert_eq!(jp_label.tags, vec!["機密性2", "可用性2", "持出禁止", "読後廃棄"]);
    }

    #[test]
    fn restriction_tag_triggers_ai_dlp_guard_even_on_internal_level() {
        let label = SensitivityLabel::from_tags(
            vec!["社内限り".to_string(), "外部AI入力禁止".to_string()],
            None,
            None,
        );
        assert_eq!(label.level, SensitivityLevel::Internal);
        assert!(label.requires_dlp_guard());
        assert!(evaluate_ai_dlp(false, Some(&label), false).is_blocked());
    }
}

