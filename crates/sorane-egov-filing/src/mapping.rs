use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::skeleton_form::{CharWidth, DynamicFormSchema};

/// Bidirectional mapping rule between a VC/Prefill claim and an e-Gov XML field.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClaimMapping {
    /// Canonical claim key (e.g. `"family_name"`, `"full_name"`, `"my_number"`, `"address.postal_code"`).
    pub claim_key: String,
    /// Optional e-Gov prefill JSON key.
    #[serde(default)]
    pub prefill_key: Option<String>,
}

/// Infer a canonical VC/Prefill claim key from an XML element's local name and XPath.
pub fn infer_vc_claim(element_name: &str, xpath: &str) -> Option<String> {
    let n = element_name.trim();
    if xpath.contains("生年月日") {
        match n {
            "元号" => return Some("birth_date.era".into()),
            "年" => return Some("birth_date.wareki_year".into()),
            "月" => return Some("birth_date.month".into()),
            "日" => return Some("birth_date.day".into()),
            _ => {}
        }
    }
    if n == "個人番号" || n == "マイナンバー" {
        return Some("my_number".into());
    }
    if n == "氏" || n == "姓" || n == "漢字氏" {
        return Some("family_name".into());
    }
    if n == "名" || n == "漢字名" {
        return Some("given_name".into());
    }
    if n == "氏名"
        || n == "被保険者氏名"
        || n == "申請者氏名"
        || n == "事業主氏名"
        || n == "使用者職氏名"
    {
        return Some("full_name".into());
    }
    if n == "フリガナ" || n == "カナ氏名" || n == "被保険者氏名フリガナ" {
        return Some("full_name_kana".into());
    }
    if n == "生年月日" {
        return Some("birth_date".into());
    }
    if n == "性別" {
        return Some("gender".into());
    }
    if n == "郵便番号" {
        return Some("address.postal_code".into());
    }
    if n == "都道府県" || n == "都道府県名" {
        return Some("address.region".into());
    }
    if n == "市区町村" || n == "市区町村名" {
        return Some("address.locality".into());
    }
    if n == "番地" || n == "町名番地" {
        return Some("address.street_address".into());
    }
    if n == "住所" || n == "所在地" || n == "事業場所在地" || n == "申請者住所" {
        return Some("address.full".into());
    }
    if n == "電話番号" || n == "連絡先電話番号" {
        return Some("phone_number".into());
    }
    if n == "事業所番号" || n == "適用事業所番号" || n == "労働保険番号" {
        return Some("establishment_number".into());
    }
    if n == "事業所名称" || n == "事業の名称" || n == "法人名" || n == "名称" {
        return Some("organization_name".into());
    }
    if n == "法人番号" {
        return Some("corporate_number".into());
    }
    if xpath.ends_with("/申請者/氏名") {
        return Some("full_name".into());
    }
    None
}

/// Convert an ISO date (`YYYY-MM-DD`, `YYYY/MM/DD`, or `YYYYMMDD`) into Japanese Wareki parts:
/// `(era_code, wareki_year, month, day)` where era_code is `"5"` (令和), `"4"` (平成), `"3"` (昭和).
pub fn iso_to_wareki(iso: &str) -> Option<(&'static str, u32, u32, u32)> {
    let digits: String = iso.chars().filter(char::is_ascii_digit).collect();
    if digits.len() != 8 {
        return None;
    }
    let year: u32 = digits[0..4].parse().ok()?;
    let month: u32 = digits[4..6].parse().ok()?;
    let day: u32 = digits[6..8].parse().ok()?;
    let ymd = year * 10000 + month * 100 + day;

    if ymd >= 2019_05_01 {
        Some(("5", year - 2018, month, day))
    } else if ymd >= 1989_01_08 {
        Some(("4", year - 1988, month, day))
    } else if ymd >= 1926_12_25 {
        Some(("3", year - 1925, month, day))
    } else {
        None
    }
}

/// Convert ASCII printable characters and spaces into Japanese full-width equivalents.
pub fn to_full_width(input: &str) -> String {
    input
        .chars()
        .map(|ch| match ch {
            ' ' => '　',
            '!'..='~' => char::from_u32(ch as u32 + 0xFEE0).unwrap_or(ch),
            _ => ch,
        })
        .collect()
}

/// Resolve a VC claim value from flat/nested VC claims, bridging syntax gaps such as:
/// - `full_name` <- `family_name` + `" "` + `given_name`
/// - `address.full` <- `address` or (`address.region` + `address.locality` + `address.street_address`)
/// - `birth_date.{era, wareki_year, year, month, day}` <- `birth_date`
pub fn resolve_claim_value(claims: &BTreeMap<String, String>, claim_key: &str) -> Option<String> {
    if let Some(direct) = claims.get(claim_key).filter(|v| !v.trim().is_empty()) {
        return Some(direct.clone());
    }
    match claim_key {
        "full_name" => {
            if let Some(name) = claims.get("name").filter(|v| !v.trim().is_empty()) {
                return Some(name.clone());
            }
            let fam = claims.get("family_name").map(String::as_str).unwrap_or("").trim();
            let giv = claims.get("given_name").map(String::as_str).unwrap_or("").trim();
            match (fam.is_empty(), giv.is_empty()) {
                (false, false) => Some(format!("{fam} {giv}")),
                (false, true) => Some(fam.to_string()),
                (true, false) => Some(giv.to_string()),
                (true, true) => None,
            }
        }
        "address.full" => {
            if let Some(addr) = claims.get("address").filter(|v| !v.trim().is_empty()) {
                return Some(addr.clone());
            }
            let parts: Vec<&str> = [
                claims.get("address.region").map(String::as_str),
                claims.get("address.locality").map(String::as_str),
                claims.get("address.street_address").map(String::as_str),
            ]
            .into_iter()
            .flatten()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
            if parts.is_empty() {
                None
            } else {
                Some(parts.concat())
            }
        }
        "birth_date.era"
        | "birth_date.wareki_year"
        | "birth_date.year"
        | "birth_date.month"
        | "birth_date.day" => {
            let bday = claims.get("birth_date")?;
            let (era, wy, m, d) = iso_to_wareki(bday)?;
            let digits: String = bday.chars().filter(char::is_ascii_digit).collect();
            match claim_key {
                "birth_date.era" => Some(era.to_string()),
                "birth_date.wareki_year" => Some(format!("{wy:02}")),
                "birth_date.year" => Some(digits[0..4].to_string()),
                "birth_date.month" => Some(format!("{m:02}")),
                "birth_date.day" => Some(format!("{d:02}")),
                _ => None,
            }
        }
        _ => None,
    }
}

impl DynamicFormSchema {
    /// Map VC / prefill claims (`claim_key -> value`) onto matching XPaths in this schema,
    /// applying `CharWidth::FullWidth` normalization when specified in constraints.
    pub fn bind_vc_claims(&self, claims: &BTreeMap<String, String>) -> BTreeMap<String, String> {
        let mut bound = BTreeMap::new();
        for field in &self.fields {
            if let Some(claim_key) = &field.vc_claim
                && let Some(mut val) = resolve_claim_value(claims, claim_key)
            {
                if field
                    .constraints
                    .as_ref()
                    .and_then(|c| c.char_width)
                    == Some(CharWidth::FullWidth)
                {
                    val = to_full_width(&val);
                }
                bound.insert(field.xpath.clone(), val);
            }
        }
        bound
    }

    /// Extract canonical VC claims back from XPath-keyed form values (bidirectional mapping).
    pub fn extract_vc_claims(&self, values: &BTreeMap<String, String>) -> BTreeMap<String, String> {
        let mut claims = BTreeMap::new();
        for field in &self.fields {
            if let Some(claim_key) = &field.vc_claim
                && let Some(val) = values.get(&field.xpath)
                && !val.trim().is_empty()
            {
                claims.entry(claim_key.clone()).or_insert_with(|| val.clone());
            }
        }
        claims
    }
}
