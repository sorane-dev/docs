// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Tag-driven classification & handling taxonomy engine.
//!
//! Instead of hardcoding a single organization's classification hierarchy,
//! documents carry structured `tags` (e.g. NCO Unified Standards CIA ratings +
//! handling restrictions, corporate tiers, FIRST TLP 2.0, or arbitrary project
//! tags). Tag semantics (category, badge colors, filename prefix, AI DLP block,
//! encryption requirement, integrity signature recommendation) are resolved from
//! data-driven built-in profiles (`nco-gov`, `corporate`, `tlp`) and optional
//! workspace/project YAML overrides (`.sorane/classification-tags.yaml` or
//! `DesignSystems/<name>/tokens.yaml`).

use std::collections::BTreeSet;
use std::path::Path;

use ibis_doc_model::Rgb;
use serde::{Deserialize, Serialize};

use crate::sensitivity::SensitivityLevel;

/// Canonical schema version for external YAML classification taxonomy files.
pub const TAXONOMY_SCHEMA_V1: &str = "sorane.classification.taxonomy.v1";

/// Workspace/project relative paths searched automatically for custom tag dictionaries.
pub const PROJECT_TAXONOMY_CANDIDATES: &[&str] = &[
    ".sorane/classification-tags.yaml",
    ".sorane/classification.yaml",
    ".sorane/classification-tags.yml",
    ".sorane/classification.yml",
];

/// Semantic category of a classification or handling tag.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TagCategory {
    Confidentiality,
    Integrity,
    Availability,
    Restriction,
    #[default]
    Custom,
}

impl TagCategory {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Confidentiality => "confidentiality",
            Self::Integrity => "integrity",
            Self::Availability => "availability",
            Self::Restriction => "restriction",
            Self::Custom => "custom",
        }
    }
}

/// Security & workflow policy flags attached to a tag definition.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TagPolicy {
    /// Block automatic dispatch to external AI assistants unless overridden per session.
    #[serde(default)]
    pub block_external_ai: bool,
    /// Require encryption when distributing or exporting externally.
    #[serde(default)]
    pub require_encryption: bool,
    /// Recommend tamper-evident digital signature / timestamp (e.g. NCO 完全性2 / 要保全情報).
    #[serde(default)]
    pub recommend_signature: bool,
    /// Recommend stripping classification markings before public release (e.g. NCO 機密性1 / Public).
    #[serde(default)]
    pub strip_on_publish: bool,
}

/// Data-driven definition of a single classification or handling restriction tag.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TagDefinition {
    /// Stable machine identifier (e.g. `"nco.c2"`, `"corp.confidential"`, `"tlp.amber"`).
    pub id: String,
    /// Canonical display label rendered in badges, banners, and metadata.
    pub label: String,
    /// Accepted aliases / shorthand spellings (case-insensitive ASCII, exact or NFKC-like JP).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<String>,
    #[serde(default)]
    pub category: TagCategory,
    /// Optional mapping onto the 4-tier interoperability level (`public`..`restricted`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sensitivity_level: Option<SensitivityLevel>,
    /// Optional hex badge background color (`#RRGGBB`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub badge_bg: Option<String>,
    /// Optional hex badge text color (`#RRGGBB`, default `#FFFFFF`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub badge_text: Option<String>,
    /// Optional filename prefix (e.g. `"【機２】"`, `"【社外秘】"`, `"[TLP-AMBER]"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filename_prefix: Option<String>,
    #[serde(default)]
    pub policy: TagPolicy,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// Collection of tag definitions representing an organization or standard profile.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClassificationTaxonomy {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema: Option<String>,
    #[serde(default = "default_profile_name")]
    pub profile: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Built-in profile names to inherit before applying `tags` overrides.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extends: Vec<String>,
    #[serde(default)]
    pub tags: Vec<TagDefinition>,
}

fn default_profile_name() -> String {
    "custom".to_string()
}

/// One resolved tag attached to a document.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedTag {
    pub raw: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub label: String,
    pub category: TagCategory,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sensitivity_level: Option<SensitivityLevel>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub badge_bg_hex: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub badge_text_hex: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub filename_prefix: Option<String>,
    pub policy: TagPolicy,
    pub known: bool,
}

/// Aggregated security & rendering policy derived from a document's tag set.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EffectivePolicySummary {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub highest_level: Option<SensitivityLevel>,
    pub block_external_ai: bool,
    pub require_encryption: bool,
    pub recommend_signature: bool,
    pub strip_on_publish: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub filename_prefix: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub primary_badge_label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub primary_badge_bg_hex: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub primary_badge_text_hex: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub resolved_tags: Vec<ResolvedTag>,
}

impl EffectivePolicySummary {
    pub fn primary_badge_rgb(&self) -> Option<Rgb> {
        self.primary_badge_bg_hex
            .as_deref()
            .and_then(parse_hex_rgb)
    }

    pub fn primary_badge_text_rgb(&self) -> Option<Rgb> {
        self.primary_badge_text_hex
            .as_deref()
            .and_then(parse_hex_rgb)
    }
}

pub(crate) fn parse_hex_rgb(raw: &str) -> Option<Rgb> {
    let hex = raw.trim().strip_prefix('#').unwrap_or(raw.trim());
    if hex.len() == 6 {
        u32::from_str_radix(hex, 16).ok().map(Rgb)
    } else {
        None
    }
}

fn normalize_tag_token(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.trim().chars() {
        // Normalize full-width ASCII digits/letters/colon/brackets used in JP government docs.
        let mapped = match c {
            '０'..='９' => char::from_u32(c as u32 - 0xFF10 + '0' as u32).unwrap_or(c),
            'Ａ'..='Ｚ' => char::from_u32(c as u32 - 0xFF21 + 'a' as u32).unwrap_or(c),
            'ａ'..='ｚ' => char::from_u32(c as u32 - 0xFF41 + 'a' as u32).unwrap_or(c),
            '：' => ':',
            '＋' => '+',
            '－' | 'ー' if out.is_ascii() => '-',
            '　' => ' ',
            other => other.to_ascii_lowercase(),
        };
        if !matches!(mapped, '【' | '】' | '[' | ']') {
            out.push(mapped);
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn tag_def(
    id: &str,
    label: &str,
    aliases: &[&str],
    category: TagCategory,
    sensitivity_level: Option<SensitivityLevel>,
    badge_bg: Option<&str>,
    filename_prefix: Option<&str>,
    policy: TagPolicy,
    description: &str,
) -> TagDefinition {
    TagDefinition {
        id: id.to_string(),
        label: label.to_string(),
        aliases: aliases.iter().map(|s| (*s).to_string()).collect(),
        category,
        sensitivity_level,
        badge_bg: badge_bg.map(str::to_string),
        badge_text: Some("#FFFFFF".to_string()),
        filename_prefix: filename_prefix.map(str::to_string),
        policy,
        description: Some(description.to_string()),
    }
}

/// Built-in NCO (National Cybersecurity Office / 国家サイバー統括室) Unified Standards profile
/// covering CIA ratings (機密性3/2/1, 完全性2/1, 可用性2/1) and standard handling restrictions.
pub fn profile_nco_gov() -> ClassificationTaxonomy {
    ClassificationTaxonomy {
        schema: Some(TAXONOMY_SCHEMA_V1.to_string()),
        profile: "nco-gov".to_string(),
        title: Some("NCO 政府機関等のサイバーセキュリティ対策のための統一基準群".to_string()),
        extends: Vec::new(),
        tags: vec![
            tag_def(
                "nco.c3",
                "機密性3",
                &[
                    "機密性３",
                    "機密性3情報",
                    "機密性３情報",
                    "機3",
                    "機３",
                    "秘密文書",
                    "極秘文書",
                    "秘文書",
                    "nco:c3",
                ],
                TagCategory::Confidentiality,
                Some(SensitivityLevel::Restricted),
                Some("#B91C1C"),
                Some("【機３】"),
                TagPolicy {
                    block_external_ai: true,
                    require_encryption: true,
                    recommend_signature: false,
                    strip_on_publish: false,
                },
                "秘密文書相当（要機密情報・最高機密区分）",
            ),
            tag_def(
                "nco.c2",
                "機密性2",
                &[
                    "機密性２",
                    "機密性2情報",
                    "機密性２情報",
                    "機2",
                    "機２",
                    "要機密情報",
                    "nco:c2",
                ],
                TagCategory::Confidentiality,
                Some(SensitivityLevel::Confidential),
                Some("#C2410C"),
                Some("【機２】"),
                TagPolicy {
                    block_external_ai: true,
                    require_encryption: true,
                    recommend_signature: false,
                    strip_on_publish: false,
                },
                "情報公開法第5条の不開示情報相当（要機密情報）",
            ),
            tag_def(
                "nco.c1",
                "機密性1",
                &["機密性１", "機密性1情報", "機密性１情報", "機1", "機１", "nco:c1"],
                TagCategory::Confidentiality,
                Some(SensitivityLevel::Public),
                Some("#15803D"),
                Some("【機１】"),
                TagPolicy {
                    block_external_ai: false,
                    require_encryption: false,
                    recommend_signature: false,
                    strip_on_publish: true,
                },
                "不開示情報を含まない情報（公表前に格付明示を削除）",
            ),
            tag_def(
                "nco.i2",
                "完全性2",
                &["完全性２", "完全性2情報", "完全性２情報", "完2", "完２", "要保全情報", "nco:i2"],
                TagCategory::Integrity,
                None,
                Some("#4F46E5"),
                None,
                TagPolicy {
                    block_external_ai: false,
                    require_encryption: false,
                    recommend_signature: true,
                    strip_on_publish: false,
                },
                "改ざん・破損防止を要する要保全情報（電子署名・タイムスタンプ推奨）",
            ),
            tag_def(
                "nco.i1",
                "完全性1",
                &["完全性１", "完全性1情報", "完全性１情報", "完1", "完１", "nco:i1"],
                TagCategory::Integrity,
                None,
                Some("#64748B"),
                None,
                TagPolicy::default(),
                "完全性2以外の情報",
            ),
            tag_def(
                "nco.a2",
                "可用性2",
                &["可用性２", "可用性2情報", "可用性２情報", "可2", "可２", "要安定情報", "nco:a2"],
                TagCategory::Availability,
                None,
                Some("#0F766E"),
                None,
                TagPolicy::default(),
                "滅失・利用不能による支障を防ぐ要安定情報",
            ),
            tag_def(
                "nco.a1",
                "可用性1",
                &["可用性１", "可用性1情報", "可用性１情報", "可1", "可１", "nco:a1"],
                TagCategory::Availability,
                None,
                Some("#64748B"),
                None,
                TagPolicy::default(),
                "可用性2以外の情報",
            ),
            tag_def(
                "nco.restrict.no_copy",
                "複製禁止",
                &["複写禁止", "no-copy", "no_copy"],
                TagCategory::Restriction,
                None,
                Some("#475569"),
                None,
                TagPolicy::default(),
                "情報の複製・コピーを禁止",
            ),
            tag_def(
                "nco.restrict.no_takeout",
                "持出禁止",
                &["持ち出し禁止", "社外持出禁止", "庁外持出禁止", "no-takeout", "no_takeout"],
                TagCategory::Restriction,
                None,
                Some("#475569"),
                None,
                TagPolicy::default(),
                "要管理対策区域外への持ち出しを禁止",
            ),
            tag_def(
                "nco.restrict.no_distribute",
                "配布禁止",
                &["再配布禁止", "転送禁止", "無断転載禁止", "no-distribute", "no_redistribute"],
                TagCategory::Restriction,
                None,
                Some("#475569"),
                None,
                TagPolicy::default(),
                "許可された範囲外への配布・転送を禁止",
            ),
            tag_def(
                "nco.restrict.encrypt",
                "暗号化必須",
                &["要暗号化", "encrypt-required", "require_encryption"],
                TagCategory::Restriction,
                None,
                Some("#7C2D12"),
                None,
                TagPolicy {
                    block_external_ai: false,
                    require_encryption: true,
                    recommend_signature: false,
                    strip_on_publish: false,
                },
                "保存・運搬・送信時の暗号化を必須化",
            ),
            tag_def(
                "nco.restrict.dispose_after_read",
                "読後廃棄",
                &["閲後廃棄", "使用後廃棄", "dispose-after-read", "dispose_after_read"],
                TagCategory::Restriction,
                None,
                Some("#475569"),
                None,
                TagPolicy::default(),
                "閲覧・利用完了後の速やかな消去・廃棄を指示",
            ),
            tag_def(
                "nco.restrict.no_external_ai",
                "外部AI入力禁止",
                &["AI入力禁止", "生成AI入力禁止", "no-external-ai", "no_external_ai", "no-ai"],
                TagCategory::Restriction,
                None,
                Some("#991B1B"),
                None,
                TagPolicy {
                    block_external_ai: true,
                    require_encryption: false,
                    recommend_signature: false,
                    strip_on_publish: false,
                },
                "外部 AI アシスタントへの入力を明示的に遮断",
            ),
        ],
    }
}

/// Built-in private-sector / general corporate classification profile.
pub fn profile_corporate() -> ClassificationTaxonomy {
    ClassificationTaxonomy {
        schema: Some(TAXONOMY_SCHEMA_V1.to_string()),
        profile: "corporate".to_string(),
        title: Some("一般企業・団体向け標準分類（極秘 / 社外秘 / 社内限り / 公開）".to_string()),
        extends: Vec::new(),
        tags: vec![
            tag_def(
                "corp.restricted",
                "極秘",
                &[
                    "厳秘",
                    "機密",
                    "秘",
                    "Highly Confidential",
                    "Strictly Confidential",
                    "Top Secret",
                    "Restricted",
                    "Secret",
                ],
                TagCategory::Confidentiality,
                Some(SensitivityLevel::Restricted),
                Some("#B91C1C"),
                Some("【極秘】"),
                TagPolicy {
                    block_external_ai: true,
                    require_encryption: true,
                    recommend_signature: false,
                    strip_on_publish: false,
                },
                "経営陣・極めて限定された関係者のみ取扱可",
            ),
            tag_def(
                "corp.confidential",
                "社外秘",
                &[
                    "部外秘",
                    "関係者限り",
                    "取扱注意",
                    "Confidential",
                    "Private",
                    "Sensitive",
                ],
                TagCategory::Confidentiality,
                Some(SensitivityLevel::Confidential),
                Some("#C2410C"),
                Some("【社外秘】"),
                TagPolicy {
                    block_external_ai: true,
                    require_encryption: false,
                    recommend_signature: false,
                    strip_on_publish: false,
                },
                "許可なく社外へ開示不可",
            ),
            tag_def(
                "corp.internal",
                "社内限り",
                &["社内", "組織内", "庁内", "Internal", "General", "Company"],
                TagCategory::Confidentiality,
                Some(SensitivityLevel::Internal),
                Some("#1D4ED8"),
                Some("【社内】"),
                TagPolicy::default(),
                "組織内部での共有向け",
            ),
            tag_def(
                "corp.public",
                "公開",
                &["社外公開可", "Public", "Non-Business"],
                TagCategory::Confidentiality,
                Some(SensitivityLevel::Public),
                Some("#15803D"),
                None,
                TagPolicy {
                    block_external_ai: false,
                    require_encryption: false,
                    recommend_signature: false,
                    strip_on_publish: true,
                },
                "外部公開可能な情報",
            ),
            tag_def(
                "corp.restrict.no_redistribute",
                "再配布禁止",
                &["転送禁止", "配布禁止", "無断転載禁止", "no-redistribute", "no_redistribute"],
                TagCategory::Restriction,
                None,
                Some("#475569"),
                None,
                TagPolicy::default(),
                "許可なく第三者へ再配布することを禁止",
            ),
            tag_def(
                "corp.restrict.no_external_ai",
                "外部AI入力禁止",
                &["AI入力禁止", "no-external-ai", "no_external_ai"],
                TagCategory::Restriction,
                None,
                Some("#991B1B"),
                None,
                TagPolicy {
                    block_external_ai: true,
                    require_encryption: false,
                    recommend_signature: false,
                    strip_on_publish: false,
                },
                "外部 AI サービスへの入力を遮断",
            ),
            tag_def(
                "corp.restrict.encrypt",
                "暗号化必須",
                &["要暗号化", "encrypt-required"],
                TagCategory::Restriction,
                None,
                Some("#7C2D12"),
                None,
                TagPolicy {
                    block_external_ai: false,
                    require_encryption: true,
                    recommend_signature: false,
                    strip_on_publish: false,
                },
                "外部共有時に暗号化を必須化",
            ),
            tag_def(
                "corp.restrict.sign",
                "電子署名推奨",
                &["改ざん防止", "要署名", "recommend-signature"],
                TagCategory::Integrity,
                None,
                Some("#4F46E5"),
                None,
                TagPolicy {
                    block_external_ai: false,
                    require_encryption: false,
                    recommend_signature: true,
                    strip_on_publish: false,
                },
                "改ざん検知のため電子署名を推奨",
            ),
        ],
    }
}

/// Built-in FIRST TLP 2.0 (Traffic Light Protocol) profile for CSIRT / threat sharing.
pub fn profile_tlp() -> ClassificationTaxonomy {
    ClassificationTaxonomy {
        schema: Some(TAXONOMY_SCHEMA_V1.to_string()),
        profile: "tlp".to_string(),
        title: Some("FIRST Traffic Light Protocol (TLP 2.0)".to_string()),
        extends: Vec::new(),
        tags: vec![
            tag_def(
                "tlp.red",
                "TLP:RED",
                &["tlp-red", "tlp_red"],
                TagCategory::Confidentiality,
                Some(SensitivityLevel::Restricted),
                Some("#B91C1C"),
                Some("[TLP-RED]"),
                TagPolicy {
                    block_external_ai: true,
                    require_encryption: true,
                    recommend_signature: false,
                    strip_on_publish: false,
                },
                "For the eyes and ears of individual recipients only; no further disclosure",
            ),
            tag_def(
                "tlp.amber_strict",
                "TLP:AMBER+STRICT",
                &["tlp-amber-strict", "tlp_amber_strict"],
                TagCategory::Confidentiality,
                Some(SensitivityLevel::Confidential),
                Some("#B45309"),
                Some("[TLP-AMBER-STRICT]"),
                TagPolicy {
                    block_external_ai: true,
                    require_encryption: true,
                    recommend_signature: false,
                    strip_on_publish: false,
                },
                "Restricted to recipient's organization only",
            ),
            tag_def(
                "tlp.amber",
                "TLP:AMBER",
                &["tlp-amber", "tlp_amber"],
                TagCategory::Confidentiality,
                Some(SensitivityLevel::Confidential),
                Some("#D97706"),
                Some("[TLP-AMBER]"),
                TagPolicy {
                    block_external_ai: true,
                    require_encryption: false,
                    recommend_signature: false,
                    strip_on_publish: false,
                },
                "Limited disclosure to recipient's organization and its clients",
            ),
            tag_def(
                "tlp.green",
                "TLP:GREEN",
                &["tlp-green", "tlp_green"],
                TagCategory::Confidentiality,
                Some(SensitivityLevel::Internal),
                Some("#15803D"),
                Some("[TLP-GREEN]"),
                TagPolicy::default(),
                "Limited disclosure within the community; not via publicly accessible channels",
            ),
            tag_def(
                "tlp.clear",
                "TLP:CLEAR",
                &["TLP:WHITE", "tlp-clear", "tlp_clear", "tlp-white"],
                TagCategory::Confidentiality,
                Some(SensitivityLevel::Public),
                Some("#334155"),
                None,
                TagPolicy {
                    block_external_ai: false,
                    require_encryption: false,
                    recommend_signature: false,
                    strip_on_publish: true,
                },
                "Disclosure is not limited",
            ),
        ],
    }
}

/// Return all built-in named profiles (`nco-gov`, `corporate`, `tlp`).
pub fn builtin_profiles() -> Vec<ClassificationTaxonomy> {
    vec![profile_nco_gov(), profile_corporate(), profile_tlp()]
}

/// Look up a built-in profile by name (case-insensitive).
pub fn builtin_profile(name: &str) -> Option<ClassificationTaxonomy> {
    match name.trim().to_ascii_lowercase().replace('_', "-").as_str() {
        "nco-gov" | "nco" | "gov" | "government" => Some(profile_nco_gov()),
        "corporate" | "corp" | "enterprise" | "business" => Some(profile_corporate()),
        "tlp" | "tlp2" | "tlp-2.0" => Some(profile_tlp()),
        "default" | "all" => Some(ClassificationTaxonomy::builtin_default()),
        _ => None,
    }
}

impl ClassificationTaxonomy {
    /// Combined default taxonomy containing `nco-gov`, `corporate`, and `tlp` definitions so
    /// documents using any standard tag resolve cleanly even without specifying a profile.
    pub fn builtin_default() -> Self {
        let mut merged = Self {
            schema: Some(TAXONOMY_SCHEMA_V1.to_string()),
            profile: "default".to_string(),
            title: Some("Combined Built-in Profiles (nco-gov + corporate + tlp)".to_string()),
            extends: vec![
                "nco-gov".to_string(),
                "corporate".to_string(),
                "tlp".to_string(),
            ],
            tags: Vec::new(),
        };
        merged.merge_from(&profile_nco_gov());
        merged.merge_from(&profile_corporate());
        merged.merge_from(&profile_tlp());
        merged
    }

    /// Merge tag definitions from `other`, overwriting entries with the same `id`.
    pub fn merge_from(&mut self, other: &ClassificationTaxonomy) {
        for incoming in &other.tags {
            if let Some(slot) = self.tags.iter_mut().find(|t| t.id == incoming.id) {
                *slot = incoming.clone();
            } else {
                self.tags.push(incoming.clone());
            }
        }
    }

    /// Merge individual tag overrides (e.g. from `DesignSystems/<name>/tokens.yaml`).
    pub fn merge_tag_defs(&mut self, defs: &[TagDefinition]) {
        for incoming in defs {
            if let Some(slot) = self.tags.iter_mut().find(|t| t.id == incoming.id) {
                *slot = incoming.clone();
            } else {
                self.tags.push(incoming.clone());
            }
        }
    }

    /// Parse a YAML taxonomy file and expand any `extends` built-in profiles.
    pub fn from_yaml(yaml: &str) -> Result<Self, String> {
        let raw: Self = serde_saphyr::from_str(yaml)
            .map_err(|e| format!("invalid classification taxonomy YAML: {e}"))?;
        let mut resolved = Self {
            schema: raw.schema.or_else(|| Some(TAXONOMY_SCHEMA_V1.to_string())),
            profile: raw.profile,
            title: raw.title,
            extends: raw.extends.clone(),
            tags: Vec::new(),
        };
        for base_name in &raw.extends {
            if let Some(base) = builtin_profile(base_name) {
                resolved.merge_from(&base);
            } else {
                return Err(format!(
                    "unknown built-in classification profile in extends: {base_name:?} (expected nco-gov, corporate, tlp, or default)"
                ));
            }
        }
        resolved.merge_tag_defs(&raw.tags);
        Ok(resolved)
    }

    /// Search upward (up to 6 ancestor directories from `base_dir`) for the nearest project
    /// taxonomy YAML file (`.sorane/classification-tags.yaml`, etc.), returning its path and
    /// parsed taxonomy when found.
    #[cfg(not(target_family = "wasm"))]
    pub fn discover_for_dir(base_dir: Option<&Path>) -> Option<(std::path::PathBuf, Self)> {
        let start = base_dir?;
        let mut cursor = Some(start);
        for _ in 0..6 {
            let dir = cursor?;
            for rel in PROJECT_TAXONOMY_CANDIDATES {
                let candidate = dir.join(rel);
                if candidate.is_file()
                    && let Ok(text) = std::fs::read_to_string(&candidate)
                    && let Ok(custom) = Self::from_yaml(&text)
                {
                    return Some((candidate, custom));
                }
            }
            cursor = dir.parent();
        }
        None
    }

    #[cfg(target_family = "wasm")]
    pub fn discover_for_dir(_base_dir: Option<&Path>) -> Option<(std::path::PathBuf, Self)> {
        None
    }

    /// Discover and resolve the effective taxonomy for a document directory and optional profile name.
    ///
    /// Search order:
    /// 1. Explicit built-in `profile` (or `builtin_default()` when omitted).
    /// 2. Nearest `.sorane/classification-tags.yaml` (walking upward up to 6 ancestor directories
    ///    from `base_dir`), merged on top so organizations can add or override tags without code changes.
    #[cfg(not(target_family = "wasm"))]
    pub fn resolve_for_dir(base_dir: Option<&Path>, profile: Option<&str>) -> Self {
        let mut base = profile
            .and_then(builtin_profile)
            .unwrap_or_else(Self::builtin_default);

        if let Some((_, custom)) = Self::discover_for_dir(base_dir) {
            if profile.is_none() || profile.is_some_and(|p| p.eq_ignore_ascii_case(&custom.profile)) {
                if !custom.extends.is_empty() && profile.is_none() {
                    return custom;
                }
                base.merge_from(&custom);
                if profile.is_none() {
                    base.profile = custom.profile;
                }
            } else {
                base.merge_from(&custom);
            }
            return base;
        }

        base
    }

    #[cfg(target_family = "wasm")]
    pub fn resolve_for_dir(_base_dir: Option<&Path>, profile: Option<&str>) -> Self {
        profile
            .and_then(builtin_profile)
            .unwrap_or_else(Self::builtin_default)
    }

    /// Resolve the effective classification taxonomy from an in-memory Vault file list
    /// (WASM / test friendly counterpart to [`Self::resolve_for_dir`]).
    pub fn resolve_from_in_memory_files(files: &[(&str, &[u8])]) -> Self {
        let mut base = Self::builtin_default();
        for cand in PROJECT_TAXONOMY_CANDIDATES {
            let norm_cand = cand.trim_start_matches("./");
            if let Some((_, bytes)) = files
                .iter()
                .find(|(path, _)| path.trim_start_matches("./") == norm_cand)
                && let Ok(text) = std::str::from_utf8(bytes)
                && let Ok(custom) = Self::from_yaml(text)
            {
                if !custom.extends.is_empty() {
                    return custom;
                }
                base.merge_from(&custom);
                base.profile = custom.profile;
                return base;
            }
        }
        base
    }

    /// Look up a single tag definition by id, canonical label, or alias.
    pub fn find_tag(&self, raw: &str) -> Option<&TagDefinition> {
        let norm = normalize_tag_token(raw);
        if norm.is_empty() {
            return None;
        }
        // 1. Exact ID match.
        if let Some(found) = self
            .tags
            .iter()
            .find(|t| normalize_tag_token(&t.id) == norm)
        {
            return Some(found);
        }
        // 2. Exact label match.
        if let Some(found) = self
            .tags
            .iter()
            .find(|t| normalize_tag_token(&t.label) == norm)
        {
            return Some(found);
        }
        // 3. Exact alias match.
        if let Some(found) = self
            .tags
            .iter()
            .find(|t| t.aliases.iter().any(|a| normalize_tag_token(a) == norm))
        {
            return Some(found);
        }
        None
    }

    /// Resolve a slice of tag strings into structured [`ResolvedTag`]s and an aggregated
    /// [`EffectivePolicySummary`]. Unknown user tags are preserved verbatim as `TagCategory::Custom`.
    pub fn resolve_tags(&self, raw_tags: &[String]) -> EffectivePolicySummary {
        let mut summary = EffectivePolicySummary::default();
        let mut seen = BTreeSet::new();

        for raw in raw_tags {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                continue;
            }
            let dedup_key = normalize_tag_token(trimmed);
            if !seen.insert(dedup_key) {
                continue;
            }
            let resolved = if let Some(def) = self.find_tag(trimmed) {
                ResolvedTag {
                    raw: trimmed.to_string(),
                    id: Some(def.id.clone()),
                    label: def.label.clone(),
                    category: def.category,
                    sensitivity_level: def.sensitivity_level,
                    badge_bg_hex: def.badge_bg.clone(),
                    badge_text_hex: def.badge_text.clone(),
                    filename_prefix: def.filename_prefix.clone(),
                    policy: def.policy,
                    known: true,
                }
            } else {
                ResolvedTag {
                    raw: trimmed.to_string(),
                    id: None,
                    label: trimmed.to_string(),
                    category: TagCategory::Custom,
                    sensitivity_level: None,
                    badge_bg_hex: None,
                    badge_text_hex: None,
                    filename_prefix: None,
                    policy: TagPolicy::default(),
                    known: false,
                }
            };

            if let Some(lvl) = resolved.sensitivity_level {
                summary.highest_level = Some(match summary.highest_level {
                    Some(cur) => cur.max(lvl),
                    None => lvl,
                });
            }
            summary.block_external_ai |= resolved.policy.block_external_ai;
            summary.require_encryption |= resolved.policy.require_encryption;
            summary.recommend_signature |= resolved.policy.recommend_signature;
            summary.strip_on_publish |= resolved.policy.strip_on_publish;
            summary.resolved_tags.push(resolved);
        }

        // Choose primary badge tag: highest-level Confidentiality tag first, else first known
        // tag with a badge color, else first tag overall.
        let primary = summary
            .resolved_tags
            .iter()
            .filter(|t| t.category == TagCategory::Confidentiality)
            .max_by_key(|t| t.sensitivity_level)
            .or_else(|| {
                summary
                    .resolved_tags
                    .iter()
                    .find(|t| t.badge_bg_hex.is_some())
            })
            .or_else(|| summary.resolved_tags.first());

        if let Some(p) = primary {
            summary.primary_badge_label = Some(p.label.clone());
            summary.primary_badge_bg_hex = p.badge_bg_hex.clone();
            summary.primary_badge_text_hex = p.badge_text_hex.clone();
            summary.filename_prefix = p.filename_prefix.clone();
        }
        if summary.filename_prefix.is_none() {
            summary.filename_prefix = summary
                .resolved_tags
                .iter()
                .find_map(|t| t.filename_prefix.clone());
        }

        summary
    }
}

/// Apply a tag-derived filename prefix (e.g. `"【機２】"`) idempotently to `filename`.
pub fn apply_filename_prefix(filename: &str, prefix: &str) -> String {
    let prefix = prefix.trim();
    if prefix.is_empty() {
        return filename.to_string();
    }
    if filename.starts_with(prefix) {
        return filename.to_string();
    }
    format!("{prefix}{filename}")
}

/// Strip any classification filename prefix defined by `taxonomy` (and built-in profiles,
/// such as `【機１】`, `【機２】`, `【社外秘】`, `[TLP-AMBER]`) from `filename`, returning
/// a clean publishable filename.
pub fn strip_filename_prefix(filename: &str, taxonomy: &ClassificationTaxonomy) -> String {
    let mut prefixes: Vec<String> = taxonomy
        .tags
        .iter()
        .filter_map(|t| t.filename_prefix.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    for builtin in ClassificationTaxonomy::builtin_default().tags {
        if let Some(p) = builtin.filename_prefix.as_deref().map(str::trim).filter(|s| !s.is_empty())
            && !prefixes.iter().any(|existing| existing == p)
        {
            prefixes.push(p.to_string());
        }
    }
    // Try longest prefixes first so `[TLP-AMBER-STRICT]` matches before `[TLP-AMBER]`.
    prefixes.sort_by(|a, b| b.len().cmp(&a.len()));

    let mut cur = filename.trim_start();
    loop {
        let mut matched = false;
        for prefix in &prefixes {
            if let Some(rest) = cur.strip_prefix(prefix.as_str()) {
                cur = rest.trim_start_matches([' ', '_', '-', '　']);
                matched = true;
                break;
            }
        }
        if !matched {
            break;
        }
    }
    if cur.is_empty() {
        filename.to_string()
    } else {
        cur.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_nco_gov_cia_and_restriction_tags_with_policies() {
        let tax = profile_nco_gov();
        let tags = vec![
            "機密性２情報".to_string(),
            "完全性2".to_string(),
            "複製禁止".to_string(),
            "暗号化必須".to_string(),
            "調達審査委員会限り".to_string(),
        ];
        let eff = tax.resolve_tags(&tags);
        assert_eq!(eff.highest_level, Some(SensitivityLevel::Confidential));
        assert!(eff.block_external_ai);
        assert!(eff.require_encryption);
        assert!(eff.recommend_signature);
        assert_eq!(eff.primary_badge_label.as_deref(), Some("機密性2"));
        assert_eq!(eff.filename_prefix.as_deref(), Some("【機２】"));
        assert_eq!(
            apply_filename_prefix("整備計画.pptx", eff.filename_prefix.as_deref().unwrap()),
            "【機２】整備計画.pptx"
        );
        // Idempotent filename prefixing
        assert_eq!(
            apply_filename_prefix("【機２】整備計画.pptx", eff.filename_prefix.as_deref().unwrap()),
            "【機２】整備計画.pptx"
        );
        // Strip prefix cleanly for public release
        assert_eq!(strip_filename_prefix("【機１】公表資料.docx", &tax), "公表資料.docx");
        assert_eq!(strip_filename_prefix("【機２】整備計画.pptx", &tax), "整備計画.pptx");
        assert_eq!(strip_filename_prefix("[TLP-AMBER-STRICT] advisory.pdf", &tax), "advisory.pdf");
        // Unknown custom tag is preserved verbatim.
        let custom = eff.resolved_tags.last().unwrap();
        assert!(!custom.known);
        assert_eq!(custom.label, "調達審査委員会限り");
        assert_eq!(custom.category, TagCategory::Custom);
    }

    #[test]
    fn loads_custom_yaml_taxonomy_extending_builtin_profile() {
        let yaml = r##"
schema: sorane.classification.taxonomy.v1
profile: acme-custom
title: Acme Corp Classification
extends:
  - tlp
tags:
  - id: acme.board
    label: 取締役会極秘
    aliases: ["board-secret", "BOD-ONLY"]
    category: confidentiality
    sensitivity_level: restricted
    badge_bg: "#7F1D1D"
    filename_prefix: "【BOD】"
    policy:
      block_external_ai: true
      require_encryption: true
      recommend_signature: true
"##;
        let tax = ClassificationTaxonomy::from_yaml(yaml).unwrap();
        assert_eq!(tax.profile, "acme-custom");
        // Custom tag resolves with custom policy & color.
        let eff = tax.resolve_tags(&["BOD-ONLY".to_string(), "TLP:AMBER".to_string()]);
        assert_eq!(eff.highest_level, Some(SensitivityLevel::Restricted));
        assert!(eff.block_external_ai);
        assert!(eff.require_encryption);
        assert!(eff.recommend_signature);
        assert_eq!(eff.primary_badge_label.as_deref(), Some("取締役会極秘"));
        assert_eq!(eff.primary_badge_bg_hex.as_deref(), Some("#7F1D1D"));
        assert_eq!(eff.filename_prefix.as_deref(), Some("【BOD】"));
        assert_eq!(strip_filename_prefix("【BOD】議案書.docx", &tax), "議案書.docx");
    }
}
