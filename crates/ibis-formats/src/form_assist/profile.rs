// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork (contributed under the ibisOffice CLA, https://github.com/ibisjp/ibis-office/issues/226)
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use std::collections::BTreeMap;

use ibis_doc_model::sd_jwt_binding::ClaimValue;
use ibis_doc_model::sd_jwt_import::{
    ParsedCredentialFormat, parse_sd_jwt, parse_single_mdoc_bytes, parse_single_mdoc_text,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::sheet_eval::value_as_display_string;

// ---------------------------------------------------------------------------
// 1. Vault Profile (`type: profile`)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VaultProfile {
    pub path: String,
    pub profile_id: String,
    pub title: String,
    pub scope: String,
    pub fields: BTreeMap<String, Value>,
}

fn flatten_yaml_fields(prefix: &str, value: &Value, out: &mut BTreeMap<String, Value>) {
    match value {
        Value::Object(map) => {
            for (k, v) in map {
                let key = if prefix.is_empty() {
                    k.clone()
                } else {
                    format!("{prefix}.{k}")
                };
                flatten_yaml_fields(&key, v, out);
            }
        }
        Value::Null => {}
        other => {
            if !prefix.is_empty() {
                out.insert(prefix.to_string(), other.clone());
            }
        }
    }
}

/// Parses an OKF `type: profile` Markdown note into a [`VaultProfile`].
pub fn parse_profile_markdown(path: &str, text: &str) -> Option<VaultProfile> {
    let fm = crate::okf::frontmatter_map(text).ok()??;
    let doc_type = fm.get("type")?.as_str()?.trim();
    if !doc_type.eq_ignore_ascii_case("profile") {
        return None;
    }
    let stem = path
        .rsplit('/')
        .next()
        .unwrap_or(path)
        .trim_end_matches(".md")
        .trim_end_matches(".markdown")
        .to_string();
    let title = fm
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&stem)
        .to_string();

    let ext = fm.get("x-sorane-profile").and_then(Value::as_object);
    let profile_id = ext
        .and_then(|o| o.get("profile_id"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&stem)
        .to_string();
    let scope = ext
        .and_then(|o| o.get("scope"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("custom")
        .to_string();

    let mut fields = BTreeMap::new();
    if let Some(ext_fields) = ext.and_then(|o| o.get("fields")) {
        flatten_yaml_fields("", ext_fields, &mut fields);
    } else if let Some(top_fields) = fm.get("fields") {
        flatten_yaml_fields("", top_fields, &mut fields);
    }
    // Also support flat custom keys in `x-sorane-profile` outside reserved meta keys.
    if fields.is_empty()
        && let Some(ext_obj) = ext
    {
        for (k, v) in ext_obj {
            if matches!(k.as_str(), "version" | "profile_id" | "scope" | "fields") {
                continue;
            }
            flatten_yaml_fields(k, v, &mut fields);
        }
    }

    Some(VaultProfile {
        path: path.to_string(),
        profile_id,
        title,
        scope,
        fields,
    })
}

/// Canonical alias groups shared across Vault profiles and SD-JWT PID / mDL claims.
const FIELD_ALIAS_GROUPS: &[&[&str]] = &[
    &["organization.name", "company.name", "company_name", "employer.name"],
    &["organization.name_kana", "company.name_kana", "company_name_kana"],
    &["organization.corporate_number", "corporate_number"],
    &["organization.invoice_number", "invoice_number", "t_number"],
    &["organization.representative", "representative", "ceo"],
    &["person.family_name", "family_name", "last_name"],
    &["person.given_name", "given_name", "first_name"],
    &["person.full_name", "full_name", "name"],
    &["person.name_kana", "name_kana", "furigana"],
    &["person.birthdate", "birthdate", "birth_date"],
    &["address.postal_code", "postal_code", "zip_code"],
    &["address.prefecture", "address.region", "prefecture", "region"],
    &["address.locality", "locality", "city"],
    &["address.street", "address.street_address", "street_address"],
    &["address.full", "address.formatted", "address"],
    &["contact.phone", "phone", "phone_number", "tel"],
    &["contact.email", "email", "mail"],
    &["bank.name", "bank_name"],
    &["bank.branch", "bank_branch"],
    &["bank.account_type", "account_type"],
    &["bank.account_number", "account_number"],
];

pub fn alias_candidates(key: &str) -> Vec<String> {
    let norm = key.trim().to_ascii_lowercase();
    let mut out = vec![key.trim().to_string()];
    if norm != out[0] {
        out.push(norm.clone());
    }
    for group in FIELD_ALIAS_GROUPS {
        if group.iter().any(|candidate| *candidate == norm) {
            for candidate in *group {
                if !out.iter().any(|existing| existing == candidate) {
                    out.push((*candidate).to_string());
                }
            }
        }
    }
    out
}

impl VaultProfile {
    /// Looks up a field value by exact key, canonical alias, or synthesized composite
    /// (`person.full_name` from `family_name` + `given_name`, `address.full` from parts).
    pub fn resolve_value(&self, key: &str) -> Option<(String, Value)> {
        let candidates = alias_candidates(key);
        for cand in &candidates {
            if let Some(val) = self.fields.get(cand) {
                return Some((cand.clone(), val.clone()));
            }
        }
        // Case-insensitive fallback
        for cand in &candidates {
            let lower = cand.to_ascii_lowercase();
            if let Some((k, val)) = self
                .fields
                .iter()
                .find(|(k, _)| k.to_ascii_lowercase() == lower)
            {
                return Some((k.clone(), val.clone()));
            }
        }
        // Synthesize `person.full_name` from family_name + given_name
        if candidates.iter().any(|c| c == "person.full_name") {
            let family = self
                .resolve_direct_str(&["person.family_name", "family_name"])
                .unwrap_or_default();
            let given = self
                .resolve_direct_str(&["person.given_name", "given_name"])
                .unwrap_or_default();
            if !family.is_empty() && !given.is_empty() {
                return Some((
                    "person.family_name+given_name".to_string(),
                    Value::String(format!("{family} {given}")),
                ));
            }
        }
        // Synthesize `address.full` from prefecture + locality + street
        if candidates.iter().any(|c| c == "address.full") {
            let pref = self
                .resolve_direct_str(&["address.prefecture", "address.region", "prefecture"])
                .unwrap_or_default();
            let loc = self
                .resolve_direct_str(&["address.locality", "locality", "city"])
                .unwrap_or_default();
            let street = self
                .resolve_direct_str(&["address.street", "address.street_address", "street_address"])
                .unwrap_or_default();
            let combined = format!("{pref}{loc}{street}");
            if !combined.trim().is_empty() {
                return Some(("address.*".to_string(), Value::String(combined)));
            }
        }
        None
    }

    fn resolve_direct_str(&self, keys: &[&str]) -> Option<String> {
        for key in keys {
            if let Some(val) = self.fields.get(*key)
                && let Some(s) = value_as_display_string(val)
                && !s.is_empty()
            {
                return Some(s);
            }
        }
        None
    }
}

/// Starter OKF `type: profile` Markdown templates (`"organization"` or `"person"`).
pub fn starter_profile_markdown(scope: &str) -> (&'static str, &'static str) {
    if scope.eq_ignore_ascii_case("person") {
        (
            "profiles/me.md",
            r#"---
type: profile
title: 本人プロフィール（個人）
tags: [profile, person]
x-sorane-profile:
  version: 1
  profile_id: person-default
  scope: person
  fields:
    person.family_name: 山田
    person.given_name: 花子
    person.full_name: 山田 花子
    person.name_kana: ヤマダ ハナコ
    person.birthdate: "1990-05-15"
    address.postal_code: "100-0001"
    address.prefecture: 東京都
    address.locality: 千代田区千代田
    address.street: "1-1-1"
    contact.phone: "090-1234-5678"
    contact.email: hanako@example.com
---

# 本人プロフィール

各種申請書・届出書のフォーム自動入力に使う個人プロフィールです。内容を書き換えて保存すると、スプレッドシートの Form Assist から 1 クリックで入力できます。
"#,
        )
    } else {
        (
            "profiles/company.md",
            r#"---
type: profile
title: 自社プロフィール（法人）
tags: [profile, company]
x-sorane-profile:
  version: 1
  profile_id: company-default
  scope: organization
  fields:
    organization.name: 株式会社サンプル
    organization.name_kana: カブシキガイシャサンプル
    organization.corporate_number: "1234567890123"
    organization.invoice_number: T1234567890123
    organization.representative: 山田 太郎
    address.postal_code: "100-0001"
    address.prefecture: 東京都
    address.locality: 千代田区千代田
    address.street: "1-1-1"
    contact.phone: "03-1234-5678"
    contact.email: billing@example.co.jp
    bank.name: サンプル銀行
    bank.branch: 本店営業部
    bank.account_type: 普通
    bank.account_number: "0123456"
---

# 自社プロフィール

請求書・見積書・各種申請書の自動入力に使う法人マスタです。内容を書き換えて保存すると、Form Assist から 1 クリックで帳票へ反映できます。
"#,
        )
    }
}

// ---------------------------------------------------------------------------
// 2. Vault Credential Summary (`.sd-jwt` / `.mdoc`)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VaultCredentialSummary {
    pub path: String,
    pub format: String,
    pub vct_or_doctype: String,
    pub issuer: Option<String>,
    pub digests_verified: usize,
    pub digests_total: usize,
    pub sig_status: String,
    pub claims: BTreeMap<String, Value>,
}

fn claim_value_to_json(v: &ClaimValue) -> Value {
    serde_json::from_str(&v.to_json()).unwrap_or(Value::Null)
}

/// Parses a Vault `.sd-jwt` or `.mdoc` file into a cached [`VaultCredentialSummary`].
pub fn parse_credential_bytes(
    path: &str,
    ext: &str,
    bytes: &[u8],
) -> Option<VaultCredentialSummary> {
    if bytes.len() > 1024 * 1024 {
        return None;
    }
    let ext_lower = ext.to_ascii_lowercase();
    let parsed = match ext_lower.as_str() {
        "sd-jwt" => {
            let text = std::str::from_utf8(bytes).ok()?;
            parse_sd_jwt(text.trim(), None).ok()?
        }
        "mdoc" => match std::str::from_utf8(bytes) {
            Ok(text)
                if text
                    .trim()
                    .bytes()
                    .all(|b| b.is_ascii_graphic() || b.is_ascii_whitespace()) =>
            {
                parse_single_mdoc_text(text.trim(), None).ok()?
            }
            _ => parse_single_mdoc_bytes(bytes, None).ok()?,
        },
        _ => return None,
    };

    let format = match parsed.format {
        ParsedCredentialFormat::SdJwt => "sd-jwt".to_string(),
        ParsedCredentialFormat::Mdoc => "mdoc".to_string(),
    };
    let sig_status = match parsed.signature_valid {
        Some(true) => "valid".to_string(),
        Some(false) => "invalid".to_string(),
        None => "unchecked".to_string(),
    };
    let mut claims = BTreeMap::new();
    for claim in &parsed.claims {
        let json_val = claim_value_to_json(&claim.value);
        if json_val.is_null() {
            continue;
        }
        if let Some((_, element)) = &claim.mdoc_element {
            claims.entry(element.clone()).or_insert_with(|| json_val.clone());
        }
        claims.insert(claim.path.clone(), json_val);
    }

    Some(VaultCredentialSummary {
        path: path.to_string(),
        format,
        vct_or_doctype: parsed.vct_or_doctype,
        issuer: parsed.issuer,
        digests_verified: parsed.digests_verified,
        digests_total: parsed.digests_total,
        sig_status,
        claims,
    })
}

impl VaultCredentialSummary {
    pub fn resolve_value(&self, key: &str) -> Option<(String, Value)> {
        let candidates = alias_candidates(key);
        for cand in &candidates {
            if let Some(val) = self.claims.get(cand) {
                return Some((cand.clone(), val.clone()));
            }
        }
        for cand in &candidates {
            let lower = cand.to_ascii_lowercase();
            if let Some((k, val)) = self
                .claims
                .iter()
                .find(|(k, _)| k.to_ascii_lowercase() == lower)
            {
                return Some((k.clone(), val.clone()));
            }
        }
        None
    }
}

