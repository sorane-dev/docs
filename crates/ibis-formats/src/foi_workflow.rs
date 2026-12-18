// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Freedom of Information (情報公開 / FOI) workflow primitives:
//! - Statutory & municipal ordinance reason-code profiles (`jp-national-foi`,
//!   `jp-appi`, `tokyo-foi`, `generic`, plus workspace `.sorane/foi-reasons.yaml`).
//! - Privacy-safe editable redaction draft project files (`.sorane-redact.json`,
//!   schema `sorane.docs.foi_redaction_project.v1`) with SHA-256 source-file verification.
//! - Official Non-Disclosure Schedule / Disclosure Table (`不開示箇所一覧表`)
//!   exporters in Markdown, Excel-friendly UTF-8 BOM CSV, and `.xlsx`.
//! - Multi-PDF batch surgical redaction + zero-leak verification + FOI readiness
//!   inspection engine (`execute_batch_pdf_redaction`).

use std::collections::BTreeMap;
use std::path::Path;

use std::sync::Arc;

use ibis_pdf::page_ops::RedactionBox;
use ibis_pdf::redaction::{
    CandidateSearchOptions, PiiPreset, RedactionOptions as PdfRedactionOptions, RedactionRegion,
    find_pdf_redaction_candidates, inspect_foi_readiness, redact_pdf_bytes,
};
use ibis_pdf::scene::PdfRect;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::pdf_redaction::{decode_pdf_image_for_redaction, stamp_redaction_reason_labels};

/// Canonical schema version for workspace custom FOI reason profile YAML files.
pub const FOI_REASONS_SCHEMA_V1: &str = "sorane.foi.reasons.v1";

/// Canonical schema version for editable FOI redaction draft project files (`.sorane-redact.json`).
pub const FOI_PROJECT_SCHEMA_V1: &str = "sorane.docs.foi_redaction_project.v1";

/// Canonical schema version for multi-PDF batch redaction summaries.
pub const FOI_BATCH_SUMMARY_SCHEMA_V1: &str = "sorane.docs.foi_batch_redaction.v1";

/// Workspace/project relative paths searched for custom municipal ordinance reason profiles.
pub const PROJECT_FOI_REASONS_CANDIDATES: &[&str] = &[
    ".sorane/foi-reasons.yaml",
    ".sorane/foi-reasons.yml",
];

/// Compute lowercase hex SHA-256 digest of a byte slice.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

/// Verify `bytes` against a bare lowercase SHA-256 hex string or an algorithm-prefixed
/// digest (`sha256:<hex>` or `sha512:<hex>`).
pub fn verify_digest_hex(bytes: &[u8], expected: &str) -> bool {
    let trimmed = expected.trim();
    if let Some((alg, hex_val)) = trimmed.split_once(':') {
        match alg.to_ascii_lowercase().as_str() {
            "sha256" => sha256_hex(bytes).eq_ignore_ascii_case(hex_val),
            "sha512" => {
                let digest = sha2::Sha512::digest(bytes);
                let mut out = String::with_capacity(128);
                for b in digest {
                    use std::fmt::Write as _;
                    let _ = write!(&mut out, "{b:02x}");
                }
                out.eq_ignore_ascii_case(hex_val)
            }
            _ => false,
        }
    } else {
        sha256_hex(bytes).eq_ignore_ascii_case(trimmed)
    }
}

/// One statutory or municipal non-disclosure reason code (不開示理由コード).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FoiReasonCode {
    /// Short code stamped inside redacted boxes and schedules (e.g. `"5条1号"`).
    pub code: String,
    /// Short human-readable title (e.g. `"個人情報"`).
    pub title: String,
    /// Statutory summary for official non-disclosure schedules.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// Broad semantic bucket (`"pii"`, `"corporate"`, `"security"`, `"deliberation"`, `"operations"`, `"other"`).
    #[serde(default = "default_reason_category")]
    pub category: String,
}

fn default_reason_category() -> String {
    "other".to_string()
}

/// Statutory / municipal ordinance profile mapping PII categories to reason codes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FoiLawProfile {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema: Option<String>,
    /// Stable profile identifier (e.g. `"jp-national-foi"`, `"jp-appi"`, `"tokyo-foi"`, `"generic"`).
    pub id: String,
    /// Display title shown in UI chips and schedule headers.
    pub title: String,
    /// Full statutory or ordinance name printed on disclosure schedules.
    #[serde(default)]
    pub statute_name: String,
    /// Default code applied to personal-information presets (`MyNumber`, `Phone`, `Email`, etc.).
    #[serde(default = "default_fallback_reason")]
    pub default_pii_reason: String,
    /// Default code applied to corporate/business presets (`CorporateNumber`).
    #[serde(default = "default_fallback_reason")]
    pub default_corporate_reason: String,
    /// Default code applied to manual text queries / user-drawn rectangles.
    #[serde(default = "default_fallback_reason")]
    pub default_manual_reason: String,
    /// Ordered catalog of valid statutory reason codes in this profile.
    #[serde(default)]
    pub reasons: Vec<FoiReasonCode>,
}

fn default_fallback_reason() -> String {
    "非開示".to_string()
}

impl FoiLawProfile {
    /// National Administrative Organs Information Disclosure Act (行政機関情報公開法).
    pub fn jp_national_foi() -> Self {
        Self {
            schema: Some(FOI_REASONS_SCHEMA_V1.to_string()),
            id: "jp-national-foi".to_string(),
            title: "国の情報公開法".to_string(),
            statute_name: "行政機関の保有する情報の公開に関する法律（第5条）".to_string(),
            default_pii_reason: "5条1号".to_string(),
            default_corporate_reason: "5条2号イ".to_string(),
            default_manual_reason: "非開示".to_string(),
            reasons: vec![
                FoiReasonCode {
                    code: "5条1号".to_string(),
                    title: "個人情報".to_string(),
                    description: "特定の個人を識別できる情報（個人に関する情報）".to_string(),
                    category: "pii".to_string(),
                },
                FoiReasonCode {
                    code: "5条2号イ".to_string(),
                    title: "法人等情報（競争上の地位）".to_string(),
                    description: "公にすることにより法人等の権利・競争上の地位その他正当な利益を害するおそれ".to_string(),
                    category: "corporate".to_string(),
                },
                FoiReasonCode {
                    code: "5条2号ロ".to_string(),
                    title: "法人等情報（任意提供・非公開約束）".to_string(),
                    description: "公にしないとの条件で任意に提供された法人・個人事業情報".to_string(),
                    category: "corporate".to_string(),
                },
                FoiReasonCode {
                    code: "5条3号".to_string(),
                    title: "国の安全・外交情報".to_string(),
                    description: "国の安全が害されるおそれ又は他国等との信頼関係が損なわれるおそれ".to_string(),
                    category: "security".to_string(),
                },
                FoiReasonCode {
                    code: "5条4号".to_string(),
                    title: "公共の安全・秩序維持".to_string(),
                    description: "犯罪の予防・鎮圧・捜査その他公共の安全と秩序の維持に支障を及ぼすおそれ".to_string(),
                    category: "security".to_string(),
                },
                FoiReasonCode {
                    code: "5条5号".to_string(),
                    title: "審議・検討・協議情報".to_string(),
                    description: "率直な意見の交換又は意思決定の中立性が不当に損なわれるおそれ".to_string(),
                    category: "deliberation".to_string(),
                },
                FoiReasonCode {
                    code: "5条6号".to_string(),
                    title: "事務・事業適正遂行情報".to_string(),
                    description: "国の機関又は地方公共団体等が行う事務又は事業の適正な遂行に支障を及ぼすおそれ".to_string(),
                    category: "operations".to_string(),
                },
                FoiReasonCode {
                    code: "非開示".to_string(),
                    title: "非開示（汎用）".to_string(),
                    description: "不開示部分".to_string(),
                    category: "other".to_string(),
                },
            ],
        }
    }

    /// Act on the Protection of Personal Information (個人情報保護法 第78条).
    pub fn jp_appi() -> Self {
        Self {
            schema: Some(FOI_REASONS_SCHEMA_V1.to_string()),
            id: "jp-appi".to_string(),
            title: "個人情報保護法".to_string(),
            statute_name: "個人情報の保護に関する法律（第78条第1項）".to_string(),
            default_pii_reason: "78条1項2号".to_string(),
            default_corporate_reason: "78条1項3号イ".to_string(),
            default_manual_reason: "非開示".to_string(),
            reasons: vec![
                FoiReasonCode {
                    code: "78条1項2号".to_string(),
                    title: "開示請求者以外の個人情報".to_string(),
                    description: "開示請求者以外の特定の個人を識別できる情報".to_string(),
                    category: "pii".to_string(),
                },
                FoiReasonCode {
                    code: "78条1項3号イ".to_string(),
                    title: "法人等情報（正当な利益）".to_string(),
                    description: "法人等の権利・競争上の地位その他正当な利益を害するおそれ".to_string(),
                    category: "corporate".to_string(),
                },
                FoiReasonCode {
                    code: "78条1項3号ロ".to_string(),
                    title: "法人等情報（任意提供）".to_string(),
                    description: "開示しないとの条件で任意に提供された法人等情報".to_string(),
                    category: "corporate".to_string(),
                },
                FoiReasonCode {
                    code: "78条1項6号".to_string(),
                    title: "審議・検討・協議情報".to_string(),
                    description: "率直な意見の交換又は意思決定の中立性が不当に損なわれるおそれ".to_string(),
                    category: "deliberation".to_string(),
                },
                FoiReasonCode {
                    code: "78条1項7号".to_string(),
                    title: "事務・事業適正遂行情報".to_string(),
                    description: "行政機関等が行う事務又は事業の適正な遂行に支障を及ぼすおそれ".to_string(),
                    category: "operations".to_string(),
                },
                FoiReasonCode {
                    code: "非開示".to_string(),
                    title: "非開示（汎用）".to_string(),
                    description: "不開示部分".to_string(),
                    category: "other".to_string(),
                },
            ],
        }
    }

    /// Tokyo Metropolitan Information Disclosure Ordinance (東京都情報公開条例 第7条).
    pub fn tokyo_foi() -> Self {
        Self {
            schema: Some(FOI_REASONS_SCHEMA_V1.to_string()),
            id: "tokyo-foi".to_string(),
            title: "東京都条例".to_string(),
            statute_name: "東京都情報公開条例（第7条）".to_string(),
            default_pii_reason: "7条2号".to_string(),
            default_corporate_reason: "7条3号".to_string(),
            default_manual_reason: "非開示".to_string(),
            reasons: vec![
                FoiReasonCode {
                    code: "7条1号".to_string(),
                    title: "法令秘情報".to_string(),
                    description: "法令又は条例の規定により公にすることができない情報".to_string(),
                    category: "security".to_string(),
                },
                FoiReasonCode {
                    code: "7条2号".to_string(),
                    title: "個人情報".to_string(),
                    description: "個人に関する情報であって特定の個人を識別できるもの".to_string(),
                    category: "pii".to_string(),
                },
                FoiReasonCode {
                    code: "7条3号".to_string(),
                    title: "法人等事業活動情報".to_string(),
                    description: "法人その他の団体又は事業を営む個人の事業活動に関する情報".to_string(),
                    category: "corporate".to_string(),
                },
                FoiReasonCode {
                    code: "7条4号".to_string(),
                    title: "公共の安全・秩序維持".to_string(),
                    description: "犯罪の予防・捜査その他公共の安全と秩序の維持に支障を及ぼすおそれ".to_string(),
                    category: "security".to_string(),
                },
                FoiReasonCode {
                    code: "7条5号".to_string(),
                    title: "審議・検討・協議情報".to_string(),
                    description: "都・国・他自治体内部等の審議・検討・協議に関する情報".to_string(),
                    category: "deliberation".to_string(),
                },
                FoiReasonCode {
                    code: "7条6号".to_string(),
                    title: "行政運営情報".to_string(),
                    description: "都・国・他自治体が行う事務又は事業の適正な遂行に支障を及ぼすおそれ".to_string(),
                    category: "operations".to_string(),
                },
                FoiReasonCode {
                    code: "非開示".to_string(),
                    title: "非開示（汎用）".to_string(),
                    description: "不開示部分".to_string(),
                    category: "other".to_string(),
                },
            ],
        }
    }

    /// Generic corporate / cross-jurisdiction profile.
    pub fn generic() -> Self {
        Self {
            schema: Some(FOI_REASONS_SCHEMA_V1.to_string()),
            id: "generic".to_string(),
            title: "汎用".to_string(),
            statute_name: "汎用黒塗り基準".to_string(),
            default_pii_reason: "個人情報".to_string(),
            default_corporate_reason: "法人情報".to_string(),
            default_manual_reason: "非開示".to_string(),
            reasons: vec![
                FoiReasonCode {
                    code: "個人情報".to_string(),
                    title: "個人情報".to_string(),
                    description: "氏名・連絡先・口座番号・個人番号等".to_string(),
                    category: "pii".to_string(),
                },
                FoiReasonCode {
                    code: "法人情報".to_string(),
                    title: "法人・取引先情報".to_string(),
                    description: "取引先機密・法人識別情報・契約条件等".to_string(),
                    category: "corporate".to_string(),
                },
                FoiReasonCode {
                    code: "機密事項".to_string(),
                    title: "機密・非公開事項".to_string(),
                    description: "社内機密・セキュリティ関連情報".to_string(),
                    category: "security".to_string(),
                },
                FoiReasonCode {
                    code: "非開示".to_string(),
                    title: "非開示".to_string(),
                    description: "その他非公開箇所".to_string(),
                    category: "other".to_string(),
                },
            ],
        }
    }

    /// Return all built-in profiles in recommended UI display order.
    pub fn all_builtins() -> Vec<Self> {
        vec![
            Self::jp_national_foi(),
            Self::jp_appi(),
            Self::tokyo_foi(),
            Self::generic(),
        ]
    }

    /// Resolve a built-in profile by ID or common alias.
    pub fn builtin(id: &str) -> Option<Self> {
        match id.trim().to_ascii_lowercase().replace('_', "-").as_str() {
            "jp-national-foi" | "national-foi" | "foi" | "jp-foi" | "行政機関情報公開法" => {
                Some(Self::jp_national_foi())
            }
            "jp-appi" | "appi" | "privacy" | "個人情報保護法" => Some(Self::jp_appi()),
            "tokyo-foi" | "tokyo" | "東京都条例" => Some(Self::tokyo_foi()),
            "generic" | "default" | "汎用" => Some(Self::generic()),
            _ => None,
        }
    }

    /// Parse a custom municipal/organization FOI reason profile from YAML.
    pub fn from_yaml_str(yaml: &str) -> Result<Self, String> {
        let mut profile: Self =
            serde_saphyr::from_str(yaml).map_err(|e| format!("failed to parse FOI reasons YAML: {e}"))?;
        if profile.id.trim().is_empty() {
            profile.id = "custom".to_string();
        }
        if profile.title.trim().is_empty() {
            profile.title = profile.id.clone();
        }
        if profile.reasons.is_empty() {
            profile.reasons.push(FoiReasonCode {
                code: profile.default_manual_reason.clone(),
                title: "非開示".to_string(),
                description: "不開示部分".to_string(),
                category: "other".to_string(),
            });
        }
        Ok(profile)
    }

    /// Discover a workspace custom `.sorane/foi-reasons.yaml` walking up to 6 parent
    /// directories from `start_dir`.
    pub fn discover_for_dir(start_dir: &Path) -> Option<(std::path::PathBuf, Self)> {
        let mut dir = if start_dir.is_file() {
            start_dir.parent()?
        } else {
            start_dir
        };
        for _ in 0..6 {
            for rel in PROJECT_FOI_REASONS_CANDIDATES {
                let candidate = dir.join(rel);
                if candidate.is_file()
                    && let Ok(text) = std::fs::read_to_string(&candidate)
                    && let Ok(profile) = Self::from_yaml_str(&text)
                {
                    return Some((candidate, profile));
                }
            }
            dir = dir.parent()?;
        }
        None
    }

    /// Resolve the default statutory reason code for a [`PiiPreset`].
    pub fn reason_for_preset(&self, preset: PiiPreset) -> &str {
        match preset {
            PiiPreset::CorporateNumber => &self.default_corporate_reason,
            PiiPreset::MyNumber
            | PiiPreset::Phone
            | PiiPreset::Email
            | PiiPreset::PostalCode
            | PiiPreset::BankAccount
            | PiiPreset::NameAddressField => &self.default_pii_reason,
        }
    }

    /// Resolve the default statutory reason code for a candidate category string
    /// (e.g. `"phone"`, `"corporate_number"`, `"query"`, `"manual"`).
    pub fn reason_for_category(&self, category: &str) -> &str {
        match category.trim().to_ascii_lowercase().as_str() {
            "corporate_number" | "corp_number" | "corporate" => &self.default_corporate_reason,
            "my_number" | "phone" | "email" | "postal_code" | "bank_account" | "jp_name_field"
            | "jp_address_field" | "pii" => &self.default_pii_reason,
            _ => &self.default_manual_reason,
        }
    }

    /// Look up the statutory description for a reason code (falling back to the code itself).
    pub fn description_for_code(&self, code: &str) -> String {
        let trimmed = code.trim();
        if let Some(found) = self.reasons.iter().find(|r| r.code == trimmed) {
            if !found.description.is_empty() {
                return format!("{}（{}）", found.title, found.description);
            }
            return found.title.clone();
        }
        if trimmed.is_empty() {
            "不開示部分".to_string()
        } else {
            trimmed.to_string()
        }
    }

    /// Cycle to the next reason code in this profile (used by interactive UI pills).
    pub fn next_reason_code(&self, current: &str) -> String {
        if self.reasons.is_empty() {
            return self.default_manual_reason.clone();
        }
        let idx = self
            .reasons
            .iter()
            .position(|r| r.code == current.trim())
            .map(|i| (i + 1) % self.reasons.len())
            .unwrap_or(0);
        self.reasons[idx].code.clone()
    }
}

/// One planned redaction box inside a privacy-safe `.sorane-redact.json` draft project.
///
/// By design this structure stores NO raw redacted PII text — only coordinates,
/// category, statutory reason code, optional reviewer note, and selection state.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FoiProjectEntry {
    pub page_1based: usize,
    /// `[x0, y0, x1, y1]` in PDF user-space points.
    pub rect: [f32; 4],
    #[serde(default = "default_entry_category")]
    pub category: String,
    #[serde(default = "default_fallback_reason")]
    pub reason: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
    #[serde(default = "default_true")]
    pub selected: bool,
}

fn default_entry_category() -> String {
    "manual".to_string()
}

fn default_true() -> bool {
    true
}

impl FoiProjectEntry {
    pub fn to_redaction_box(&self) -> RedactionBox {
        RedactionBox {
            page_1based: self.page_1based,
            rect: PdfRect {
                x0: self.rect[0].min(self.rect[2]),
                y0: self.rect[1].min(self.rect[3]),
                x1: self.rect[0].max(self.rect[2]),
                y1: self.rect[1].max(self.rect[3]),
            },
        }
    }
}

/// Editable, version-controllable FOI redaction draft project (`.sorane-redact.json`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FoiRedactionProject {
    pub schema: String,
    pub law_profile: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source_filename: String,
    /// Lowercase hex SHA-256 of the source PDF to detect stale drafts if the source changed.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source_sha256: String,
    #[serde(default)]
    pub updated_unix: i64,
    #[serde(default = "default_true")]
    pub stamp_reason_labels: bool,
    #[serde(default)]
    pub strip_classification_label: bool,
    #[serde(default)]
    pub entries: Vec<FoiProjectEntry>,
}

impl FoiRedactionProject {
    pub fn new(
        law_profile: impl Into<String>,
        source_filename: impl Into<String>,
        source_pdf_bytes: &[u8],
        updated_unix: i64,
        entries: Vec<FoiProjectEntry>,
    ) -> Self {
        Self {
            schema: FOI_PROJECT_SCHEMA_V1.to_string(),
            law_profile: law_profile.into(),
            source_filename: source_filename.into(),
            source_sha256: sha256_hex(source_pdf_bytes),
            updated_unix,
            stamp_reason_labels: true,
            strip_classification_label: false,
            entries,
        }
    }

    /// Return `true` iff the recorded `source_sha256` matches `pdf_bytes` (or was omitted).
    pub fn verify_source_sha256(&self, pdf_bytes: &[u8]) -> bool {
        if self.source_sha256.trim().is_empty() {
            return true;
        }
        self.source_sha256.eq_ignore_ascii_case(&sha256_hex(pdf_bytes))
    }

    pub fn to_json_pretty(&self) -> Result<String, String> {
        serde_json::to_string_pretty(self)
            .map_err(|e| format!("failed to serialize FOI redaction project: {e}"))
    }

    pub fn from_json_str(raw: &str) -> Result<Self, String> {
        let project: Self = serde_json::from_str(raw)
            .map_err(|e| format!("failed to parse .sorane-redact.json project: {e}"))?;
        if !project.schema.is_empty() && project.schema != FOI_PROJECT_SCHEMA_V1 {
            return Err(format!(
                "unsupported FOI redaction project schema `{}` (expected `{FOI_PROJECT_SCHEMA_V1}`)",
                project.schema
            ));
        }
        Ok(project)
    }

    /// Extract selected `(RedactionBox, reason)` pairs ready for final redaction or review preview.
    pub fn selected_labeled_boxes(&self) -> Vec<(RedactionBox, String)> {
        self.entries
            .iter()
            .filter(|e| e.selected)
            .map(|e| (e.to_redaction_box(), e.reason.clone()))
            .collect()
    }
}

/// One row of an official Non-Disclosure Schedule (`不開示箇所一覧表`).
/// Strictly privacy-safe: never carries raw redacted PII text.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FoiScheduleRow {
    pub source_filename: String,
    pub index: usize,
    pub page_1based: usize,
    pub category: String,
    pub reason_code: String,
    pub reason_description: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
}

/// Build [`FoiScheduleRow`] items from labeled entries and a law profile.
pub fn build_schedule_rows(
    source_filename: &str,
    items: &[(usize, String, String, String)],
    profile: &FoiLawProfile,
) -> Vec<FoiScheduleRow> {
    items
        .iter()
        .enumerate()
        .map(|(idx, (page_1based, category, reason_code, note))| {
            let code = if reason_code.trim().is_empty() {
                profile.reason_for_category(category).to_string()
            } else {
                reason_code.trim().to_string()
            };
            let desc = profile.description_for_code(&code);
            FoiScheduleRow {
                source_filename: source_filename.to_string(),
                index: idx + 1,
                page_1based: *page_1based,
                category: category.clone(),
                reason_code: code,
                reason_description: desc,
                note: note.clone(),
            }
        })
        .collect()
}

fn md_escape_cell(text: &str) -> String {
    text.replace('|', "\\|").replace(['\r', '\n'], " ")
}

/// Render an official Non-Disclosure Schedule (`不開示箇所一覧表`) as Markdown,
/// including per-clause summary counts and a numbered detail table.
pub fn render_foi_schedule_markdown(
    title: &str,
    rows: &[FoiScheduleRow],
    profile: &FoiLawProfile,
) -> String {
    let mut out = String::new();
    let heading = if title.trim().is_empty() {
        "不開示箇所一覧表"
    } else {
        title.trim()
    };
    out.push_str(&format!("# {heading}\n\n"));
    out.push_str(&format!(
        "- 根拠法令・条例プロファイル: **{}** (`{}`)\n",
        profile.statute_name, profile.id
    ));
    out.push_str(&format!("- 不開示箇所合計: **{} 件**\n\n", rows.len()));

    let mut by_reason: BTreeMap<&str, usize> = BTreeMap::new();
    for r in rows {
        *by_reason.entry(r.reason_code.as_str()).or_insert(0) += 1;
    }
    if !by_reason.is_empty() {
        out.push_str("## 条項別集計\n\n");
        out.push_str("| 根拠条項 | 件数 | 理由概要 |\n");
        out.push_str("|---|---:|---|\n");
        for (code, count) in by_reason {
            let desc = profile.description_for_code(code);
            out.push_str(&format!(
                "| {} | {} | {} |\n",
                md_escape_cell(code),
                count,
                md_escape_cell(&desc)
            ));
        }
        out.push('\n');
    }

    out.push_str("## 不開示箇所明細\n\n");
    out.push_str("| 通番 | 対象ファイル | ページ | 種別 | 根拠条項 | 不開示理由の概要 | 備考 |\n");
    out.push_str("|---:|---|---:|---|---|---|---|\n");
    for r in rows {
        out.push_str(&format!(
            "| {} | {} | P.{} | {} | {} | {} | {} |\n",
            r.index,
            md_escape_cell(&r.source_filename),
            r.page_1based,
            md_escape_cell(&r.category),
            md_escape_cell(&r.reason_code),
            md_escape_cell(&r.reason_description),
            md_escape_cell(&r.note),
        ));
    }
    out
}

fn csv_escape_field(text: &str) -> String {
    if text.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", text.replace('"', "\"\""))
    } else {
        text.to_string()
    }
}

fn render_foi_schedule_csv_body(rows: &[FoiScheduleRow], profile: &FoiLawProfile) -> String {
    let mut out = String::new();
    out.push_str("通番,対象ファイル,ページ,種別,根拠条項,不開示理由の概要,適用法令,備考\r\n");
    for r in rows {
        let fields = [
            r.index.to_string(),
            r.source_filename.clone(),
            r.page_1based.to_string(),
            r.category.clone(),
            r.reason_code.clone(),
            r.reason_description.clone(),
            profile.statute_name.clone(),
            r.note.clone(),
        ];
        let line: Vec<String> = fields.iter().map(|f| csv_escape_field(f)).collect();
        out.push_str(&line.join(","));
        out.push_str("\r\n");
    }
    out
}

/// Render an official Non-Disclosure Schedule (`不開示箇所一覧表`) as UTF-8 CSV
/// prefixed with a UTF-8 BOM (`\u{FEFF}`) so Japanese Excel opens it cleanly.
pub fn render_foi_schedule_csv(rows: &[FoiScheduleRow], profile: &FoiLawProfile) -> Vec<u8> {
    let body = render_foi_schedule_csv_body(rows, profile);
    let mut bytes = Vec::with_capacity(3 + body.len());
    bytes.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
    bytes.extend_from_slice(body.as_bytes());
    bytes
}

/// Build an official Non-Disclosure Schedule (`不開示箇所一覧表`) as an `.xlsx`
/// workbook with literal text cells (preventing spreadsheet formula injection).
pub fn build_foi_schedule_xlsx(
    rows: &[FoiScheduleRow],
    profile: &FoiLawProfile,
) -> Result<Vec<u8>, String> {
    let csv_body = render_foi_schedule_csv_body(rows, profile);
    crate::csv::workbook_from_literal_fields(&csv_body, "不開示箇所一覧", None)
        .map_err(|e| format!("failed to build FOI schedule XLSX: {e}"))
}

/// Configuration for multi-PDF batch surgical FOI redaction.
#[derive(Clone, Debug)]
pub struct BatchRedactionConfig {
    pub presets: Vec<PiiPreset>,
    pub queries: Vec<String>,
    pub profile: FoiLawProfile,
    pub stamp_reason_labels: bool,
    pub strip_classification_label: bool,
    pub created_unix: i64,
}

impl Default for BatchRedactionConfig {
    fn default() -> Self {
        Self {
            presets: PiiPreset::ALL.to_vec(),
            queries: Vec::new(),
            profile: FoiLawProfile::jp_national_foi(),
            stamp_reason_labels: true,
            strip_classification_label: false,
            created_unix: 0,
        }
    }
}

/// Per-file summary entry recorded inside `batch-summary.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BatchRedactionFileSummary {
    pub source_filename: String,
    pub redacted_filename: String,
    pub audit_filename: String,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub source_sha256: String,
    pub output_sha256: String,
    pub boxes_applied: usize,
    pub verified_zero_leak: bool,
    pub foi_ready: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub readiness_failed_checks: Vec<String>,
}

/// Produced artifacts for a single PDF in a batch run.
#[derive(Clone, Debug)]
pub struct BatchRedactionFileOutput {
    pub summary: BatchRedactionFileSummary,
    pub redacted_pdf: Option<Vec<u8>>,
    pub audit_json: Option<String>,
}

/// Combined summary JSON (`batch-summary.json`) for a multi-PDF batch redaction run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BatchRedactionSummary {
    pub schema: String,
    pub created_unix: i64,
    pub law_profile: String,
    pub statute_name: String,
    pub total_files: usize,
    pub succeeded_files: usize,
    pub verified_zero_leak_files: usize,
    pub foi_ready_files: usize,
    pub total_redactions: usize,
    pub files: Vec<BatchRedactionFileSummary>,
}

/// Full result of [`execute_batch_pdf_redaction`].
#[derive(Clone, Debug)]
pub struct BatchRedactionOutput {
    pub summary: BatchRedactionSummary,
    pub files: Vec<BatchRedactionFileOutput>,
    pub schedule_rows: Vec<FoiScheduleRow>,
}

fn redacted_output_stem(filename: &str) -> String {
    let base = Path::new(filename)
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("document");
    base.to_string()
}

/// Execute forensic-grade FOI surgical redaction across multiple PDFs in one pass:
/// 1. Scan PII presets & queries on every PDF.
/// 2. Apply surgical content/XObject/image/vector/hidden-metadata/off-CropBox redaction
///    (`RedactionOptions::foi_default()`).
/// 3. Optionally stamp statutory reason-code labels from `config.profile`.
/// 4. Run mandatory `verify_redaction` AND third-party `inspect_foi_readiness`.
/// 5. Emit redacted PDFs, per-file privacy-safe `*.audit.json`, combined
///    `BatchRedactionSummary`, and combined `Vec<FoiScheduleRow>`.
pub fn execute_batch_pdf_redaction(
    inputs: &[(String, Vec<u8>)],
    config: &BatchRedactionConfig,
) -> BatchRedactionOutput {
    let query_refs: Vec<&str> = config.queries.iter().map(String::as_str).collect();
    let mut file_outputs = Vec::with_capacity(inputs.len());
    let mut file_summaries = Vec::with_capacity(inputs.len());
    let mut all_schedule_rows = Vec::new();
    let mut global_index = 0usize;

    let mut succeeded_files = 0usize;
    let mut verified_zero_leak_files = 0usize;
    let mut foi_ready_files = 0usize;
    let mut total_redactions = 0usize;

    for (filename, pdf_bytes) in inputs {
        let stem = redacted_output_stem(filename);
        let redacted_filename = format!("{stem}-redacted.pdf");
        let audit_filename = format!("{stem}-redacted.audit.json");
        let source_sha = sha256_hex(pdf_bytes);

        let search_opts = CandidateSearchOptions {
            presets: config.presets.clone(),
            custom_phrases: config.queries.clone(),
            ..Default::default()
        };
        let scan_res = find_pdf_redaction_candidates(pdf_bytes, &search_opts);
        let candidates = match scan_res {
            Ok(c) => c,
            Err(err) => {
                let summary = BatchRedactionFileSummary {
                    source_filename: filename.clone(),
                    redacted_filename,
                    audit_filename,
                    ok: false,
                    error: Some(err.to_string()),
                    source_sha256: source_sha,
                    output_sha256: String::new(),
                    boxes_applied: 0,
                    verified_zero_leak: false,
                    foi_ready: false,
                    readiness_failed_checks: vec!["scan_failed".to_string()],
                };
                file_summaries.push(summary.clone());
                file_outputs.push(BatchRedactionFileOutput {
                    summary,
                    redacted_pdf: None,
                    audit_json: None,
                });
                continue;
            }
        };

        let mut regions = Vec::new();
        let mut labeled = Vec::new();
        let mut file_rows = Vec::new();
        for cand in &candidates {
            let category = cand.kind.as_str().to_string();
            let reason = config.profile.reason_for_category(&category).to_string();
            let page_1based = cand.page_index + 1;
            for &rect in &cand.rects {
                let rbox = RedactionBox { page_1based, rect };
                regions.push(RedactionRegion {
                    page_index: cand.page_index,
                    rect,
                    reason_label: None,
                });
                labeled.push((rbox, reason.clone()));
                global_index += 1;
                file_rows.push(FoiScheduleRow {
                    source_filename: filename.clone(),
                    index: global_index,
                    page_1based,
                    category: category.clone(),
                    reason_description: config.profile.description_for_code(&reason),
                    reason_code: reason.clone(),
                    note: String::new(),
                });
            }
        }

        let mut working_bytes = pdf_bytes.clone();
        let mut classification_stripped = false;
        if config.strip_classification_label {
            let mut strip_opts = crate::sensitivity::RemoveLabelOptions::default();
            strip_opts.allow_confidential = true;
            strip_opts.sanitize = false;
            if let Ok((cleaned, rep)) = crate::sensitivity::remove_classification_label(
                &working_bytes,
                Some(filename),
                &strip_opts,
            ) {
                working_bytes = cleaned;
                classification_stripped = rep.classification_removed;
            }
        }

        let mut forbidden: Vec<String> = config.queries.clone();
        for cand in &candidates {
            if !cand.matched_text.is_empty() && !forbidden.contains(&cand.matched_text) {
                forbidden.push(cand.matched_text.clone());
            }
        }

        let boxes_applied = regions.len();
        let options = PdfRedactionOptions {
            regions,
            forbidden_phrases: forbidden,
            strip_hidden_data: true,
            custom_image_decoder: Some(Arc::new(|_dict, raw| {
                Ok(decode_pdf_image_for_redaction(raw))
            })),
            ..Default::default()
        };
        let redact_res = redact_pdf_bytes(&working_bytes, &options);
        let (mut redacted_pdf, report) = match redact_res {
            Ok(out) => (out.bytes, out.report),
            Err(err) => {
                let summary = BatchRedactionFileSummary {
                    source_filename: filename.clone(),
                    redacted_filename,
                    audit_filename,
                    ok: false,
                    error: Some(err.to_string()),
                    source_sha256: source_sha,
                    output_sha256: String::new(),
                    boxes_applied: 0,
                    verified_zero_leak: false,
                    foi_ready: false,
                    readiness_failed_checks: vec!["redaction_failed".to_string()],
                };
                file_summaries.push(summary.clone());
                file_outputs.push(BatchRedactionFileOutput {
                    summary,
                    redacted_pdf: None,
                    audit_json: None,
                });
                continue;
            }
        };

        let verified_zero_leak = report.leak_check.is_clean();

        if config.stamp_reason_labels && !labeled.is_empty() {
            if let Ok(stamped) = stamp_redaction_reason_labels(&redacted_pdf, &labeled) {
                redacted_pdf = stamped;
            }
        }

        let readiness = inspect_foi_readiness(&redacted_pdf, &config.presets, &query_refs).ok();
        let foi_ready = readiness.as_ref().is_some_and(|r| r.ready);
        let readiness_failed_checks: Vec<String> = readiness
            .as_ref()
            .map(|r| {
                r.checks
                    .iter()
                    .filter(|c| !c.passed)
                    .map(|c| c.id.clone())
                    .collect()
            })
            .unwrap_or_else(|| vec!["readiness_error".to_string()]);

        let output_sha = sha256_hex(&redacted_pdf);
        let reason_counts = {
            let mut counts: BTreeMap<String, usize> = BTreeMap::new();
            for row in &file_rows {
                *counts.entry(row.reason_code.clone()).or_insert(0) += 1;
            }
            counts
        };

        let audit_value = serde_json::json!({
            "schema": "sorane.docs.pdf_redaction_audit.v1",
            "created_unix": config.created_unix,
            "law_profile": config.profile.id,
            "source_filename": filename,
            "source_sha256": source_sha,
            "output_filename": redacted_filename,
            "output_sha256": output_sha,
            "redacted_pages": report.pages_redacted,
            "boxes_applied": boxes_applied,
            "removed_text_ops": report.glyphs_removed,
            "removed_glyphs": report.glyphs_removed,
            "removed_annots": report.annotations_removed,
            "removed_vector_paths": report.vectors_redacted,
            "redacted_form_xobjects": report.forms_redacted,
            "redacted_images": report.images_redacted,
            "stripped_hidden_entries": usize::from(options.strip_hidden_data),
            "strip_metadata": options.strip_hidden_data,
            "classification_stripped": classification_stripped,
            "reason_summary": reason_counts,
            "verified_zero_leak": verified_zero_leak,
            "foi_ready": foi_ready,
            "readiness_failed_checks": readiness_failed_checks,
        });
        let audit_json = serde_json::to_string_pretty(&audit_value).ok();

        succeeded_files += 1;
        if verified_zero_leak {
            verified_zero_leak_files += 1;
        }
        if foi_ready {
            foi_ready_files += 1;
        }
        total_redactions += boxes_applied;
        all_schedule_rows.extend(file_rows);

        let summary = BatchRedactionFileSummary {
            source_filename: filename.clone(),
            redacted_filename,
            audit_filename,
            ok: true,
            error: None,
            source_sha256: source_sha,
            output_sha256: output_sha,
            boxes_applied,
            verified_zero_leak,
            foi_ready,
            readiness_failed_checks,
        };
        file_summaries.push(summary.clone());
        file_outputs.push(BatchRedactionFileOutput {
            summary,
            redacted_pdf: Some(redacted_pdf),
            audit_json,
        });
    }

    let summary = BatchRedactionSummary {
        schema: FOI_BATCH_SUMMARY_SCHEMA_V1.to_string(),
        created_unix: config.created_unix,
        law_profile: config.profile.id.clone(),
        statute_name: config.profile.statute_name.clone(),
        total_files: inputs.len(),
        succeeded_files,
        verified_zero_leak_files,
        foi_ready_files,
        total_redactions,
        files: file_summaries,
    };

    BatchRedactionOutput {
        summary,
        files: file_outputs,
        schedule_rows: all_schedule_rows,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_minimal_pdf_with_text(text: &str) -> Vec<u8> {
        let mut pdf = Vec::new();
        pdf.extend_from_slice(b"%PDF-1.7\n");
        let stream = format!("BT /F1 12 Tf 72 720 Td ({text}) Tj ET\n");
        let objs: Vec<Vec<u8>> = vec![
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Resources << /Font << /F1 5 0 R >> >> /Contents 4 0 R >>".to_vec(),
            format!("<< /Length {} >>\nstream\n{stream}endstream", stream.len()).into_bytes(),
            b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec(),
        ];
        let mut offsets = Vec::new();
        for (i, body) in objs.iter().enumerate() {
            offsets.push(pdf.len());
            pdf.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
            pdf.extend_from_slice(body);
            pdf.extend_from_slice(b"\nendobj\n");
        }
        let xref = pdf.len();
        pdf.extend_from_slice(
            format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes(),
        );
        for off in offsets {
            pdf.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
        }
        pdf.extend_from_slice(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
                objs.len() + 1
            )
            .as_bytes(),
        );
        pdf
    }

    #[test]
    fn builtin_law_profiles_map_presets_and_cycle_reason_codes() {
        let national = FoiLawProfile::builtin("jp-national-foi").unwrap();
        assert_eq!(national.reason_for_preset(PiiPreset::Phone), "5条1号");
        assert_eq!(national.reason_for_preset(PiiPreset::CorporateNumber), "5条2号イ");
        assert_eq!(national.next_reason_code("5条1号"), "5条2号イ");

        let appi = FoiLawProfile::builtin("jp-appi").unwrap();
        assert_eq!(appi.reason_for_preset(PiiPreset::Email), "78条1項2号");
        assert_eq!(appi.reason_for_preset(PiiPreset::CorporateNumber), "78条1項3号イ");

        let tokyo = FoiLawProfile::builtin("tokyo-foi").unwrap();
        assert_eq!(tokyo.reason_for_preset(PiiPreset::MyNumber), "7条2号");
        assert_eq!(tokyo.reason_for_preset(PiiPreset::CorporateNumber), "7条3号");
    }

    #[test]
    fn custom_municipal_yaml_profile_parses_and_discovers_in_workspace() {
        let yaml = r#"
schema: sorane.foi.reasons.v1
id: osaka-city-foi
title: 大阪市情報公開条例
statute_name: 大阪市情報公開条例（第7条）
default_pii_reason: 7条1号
default_corporate_reason: 7条2号
default_manual_reason: 非開示
reasons:
  - code: 7条1号
    title: 個人情報
    description: 個人識別情報
    category: pii
  - code: 7条2号
    title: 法人等情報
    description: 法人事業情報
    category: corporate
"#;
        let profile = FoiLawProfile::from_yaml_str(yaml).unwrap();
        assert_eq!(profile.id, "osaka-city-foi");
        assert_eq!(profile.reason_for_category("phone"), "7条1号");
        assert_eq!(profile.reason_for_category("corporate_number"), "7条2号");

        let dir = tempfile::tempdir().unwrap();
        let sorane_dir = dir.path().join(".sorane");
        std::fs::create_dir_all(&sorane_dir).unwrap();
        std::fs::write(sorane_dir.join("foi-reasons.yaml"), yaml).unwrap();
        let nested = dir.path().join("cases").join("2026");
        std::fs::create_dir_all(&nested).unwrap();

        let (found_path, discovered) = FoiLawProfile::discover_for_dir(&nested).unwrap();
        assert!(found_path.ends_with(".sorane/foi-reasons.yaml"));
        assert_eq!(discovered.id, "osaka-city-foi");
    }

    #[test]
    fn redaction_project_roundtrips_without_pii_and_verifies_source_hash() {
        let pdf_a = build_minimal_pdf_with_text("Contact: alice@example.com");
        let pdf_b = build_minimal_pdf_with_text("Contact: bob@example.com");
        let project = FoiRedactionProject::new(
            "jp-national-foi",
            "case-001.pdf",
            &pdf_a,
            1_760_000_000,
            vec![FoiProjectEntry {
                page_1based: 1,
                rect: [72.0, 710.0, 220.0, 732.0],
                category: "email".to_string(),
                reason: "5条1号".to_string(),
                note: "申請者連絡先".to_string(),
                selected: true,
            }],
        );

        let json = project.to_json_pretty().unwrap();
        assert!(!json.contains("alice@example.com"));
        let parsed = FoiRedactionProject::from_json_str(&json).unwrap();
        assert_eq!(parsed, project);
        assert!(parsed.verify_source_sha256(&pdf_a));
        assert!(!parsed.verify_source_sha256(&pdf_b));
        assert_eq!(parsed.selected_labeled_boxes().len(), 1);
    }

    #[test]
    fn schedule_exporters_emit_markdown_utf8_bom_csv_and_valid_xlsx() {
        let profile = FoiLawProfile::jp_national_foi();
        let rows = build_schedule_rows(
            "contract.pdf",
            &[
                (1, "email".to_string(), "5条1号".to_string(), "担当者連絡先".to_string()),
                (2, "corporate_number".to_string(), "5条2号イ".to_string(), "入札価格,備考".to_string()),
            ],
            &profile,
        );

        let md = render_foi_schedule_markdown("開示決定 不開示箇所一覧表", &rows, &profile);
        assert!(md.contains("行政機関の保有する情報の公開に関する法律"));
        assert!(md.contains("| 5条1号 | 1 |"));
        assert!(md.contains("| 5条2号イ | 1 |"));
        assert!(md.contains("contract.pdf"));

        let csv = render_foi_schedule_csv(&rows, &profile);
        assert!(csv.starts_with(&[0xEF, 0xBB, 0xBF]), "CSV must include UTF-8 BOM");
        let csv_str = std::str::from_utf8(&csv[3..]).unwrap();
        assert!(csv_str.contains("\"入札価格,備考\""));

        let xlsx = build_foi_schedule_xlsx(&rows, &profile).unwrap();
        assert!(xlsx.starts_with(b"PK\x03\x04"), "XLSX must be a valid ZIP archive");
        let opened = crate::read_xlsx(&xlsx).unwrap();
        assert!(!opened.slides.is_empty());
    }

    #[test]
    fn batch_redaction_processes_multiple_pdfs_verifies_zero_leak_and_emits_combined_schedule() {
        let pdf1 = build_minimal_pdf_with_text("Public OK / Tel 090-1234-5678 / End");
        let pdf2 = build_minimal_pdf_with_text("Notice / Mail secret@example.jp / Done");

        let config = BatchRedactionConfig {
            presets: vec![PiiPreset::Phone, PiiPreset::Email],
            queries: Vec::new(),
            profile: FoiLawProfile::tokyo_foi(),
            stamp_reason_labels: true,
            strip_classification_label: false,
            created_unix: 1_760_000_000,
        };

        let out = execute_batch_pdf_redaction(
            &[
                ("doc1.pdf".to_string(), pdf1),
                ("doc2.pdf".to_string(), pdf2),
            ],
            &config,
        );

        assert_eq!(out.summary.total_files, 2);
        assert_eq!(out.summary.succeeded_files, 2);
        assert_eq!(out.summary.verified_zero_leak_files, 2);
        assert_eq!(
            out.summary.foi_ready_files,
            2,
            "failed checks: {:?}",
            out.files
                .iter()
                .map(|f| (&f.summary.source_filename, &f.summary.readiness_failed_checks))
                .collect::<Vec<_>>()
        );
        assert_eq!(out.summary.total_redactions, 2);
        assert_eq!(out.schedule_rows.len(), 2);
        assert_eq!(out.schedule_rows[0].reason_code, "7条2号");
        assert_eq!(out.schedule_rows[1].reason_code, "7条2号");

        for file in &out.files {
            assert!(file.summary.verified_zero_leak);
            assert!(file.summary.foi_ready);
            let audit = file.audit_json.as_ref().unwrap();
            assert!(!audit.contains("090-1234-5678"));
            assert!(!audit.contains("secret@example.jp"));
        }
    }
}
