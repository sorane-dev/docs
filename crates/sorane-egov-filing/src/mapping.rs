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
    if xpath.contains("資格取得年月日") {
        match n {
            "元号" => return Some("qualification_date.era".into()),
            "年" => return Some("qualification_date.wareki_year".into()),
            "月" => return Some("qualification_date.month".into()),
            "日" => return Some("qualification_date.day".into()),
            _ => {}
        }
    }
    if xpath.contains("資格喪失年月日") || xpath.contains("離職年月日") {
        match n {
            "元号" => return Some("loss_date.era".into()),
            "年" => return Some("loss_date.wareki_year".into()),
            "月" => return Some("loss_date.month".into()),
            "日" => return Some("loss_date.day".into()),
            _ => {}
        }
    }
    if xpath.contains("災害発生年月日") || xpath.contains("負傷年月日") || xpath.contains("傷病年月日") {
        match n {
            "元号" => return Some("accident_date.era".into()),
            "年" => return Some("accident_date.wareki_year".into()),
            "月" => return Some("accident_date.month".into()),
            "日" => return Some("accident_date.day".into()),
            _ => {}
        }
    }
    if xpath.contains("出産予定日") || xpath.contains("出産年月日") {
        match n {
            "元号" => return Some("delivery_date.era".into()),
            "年" => return Some("delivery_date.wareki_year".into()),
            "月" => return Some("delivery_date.month".into()),
            "日" => return Some("delivery_date.day".into()),
            _ => {}
        }
    }
    if xpath.contains("死亡年月日") {
        match n {
            "元号" => return Some("death_date.era".into()),
            "年" => return Some("death_date.wareki_year".into()),
            "月" => return Some("death_date.month".into()),
            "日" => return Some("death_date.day".into()),
            _ => {}
        }
    }
    if n == "個人番号" || n == "マイナンバー" {
        return Some("my_number".into());
    }
    if n == "基礎年金番号" {
        return Some("basic_pension_number".into());
    }
    if n == "被保険者番号" || n == "雇用保険被保険者番号" {
        return Some("insured_person_number".into());
    }
    if n == "被保険者整理番号" || n == "整理番号" {
        return Some("insured_serial_number".into());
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
        || n == "産業医氏名"
        || n == "衛生管理者氏名"
    {
        return Some("full_name".into());
    }
    if n == "フリガナ" || n == "カナ氏名" || n == "被保険者氏名フリガナ" {
        return Some("full_name_kana".into());
    }
    if n == "生年月日" {
        return Some("birth_date".into());
    }
    if n == "資格取得年月日" {
        return Some("qualification_date".into());
    }
    if n == "資格喪失年月日" || n == "離職年月日" {
        return Some("loss_date".into());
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
    if n == "事業の種類" || n == "業種" {
        return Some("industry_type".into());
    }
    if n == "法人番号" {
        return Some("corporate_number".into());
    }
    if n == "金融機関名" || n == "銀行名" {
        return Some("bank_name".into());
    }
    if n == "支店名" || n == "店舗名" {
        return Some("branch_name".into());
    }
    if n == "預金種目" || n == "口座種別" {
        return Some("account_type".into());
    }
    if n == "口座番号" {
        return Some("account_number".into());
    }
    if n == "賃金月額" || n == "報酬月額" || n == "標準報酬月額" {
        return Some("wage_amount".into());
    }
    if n == "労働者数" || n == "常時使用労働者数" || n == "受診労働者数" {
        return Some("employee_count".into());
    }
    if n == "医療機関名称" || n == "病院名称" {
        return Some("medical_institution".into());
    }
    if n == "傷病名" || n == "傷病の部位" {
        return Some("injury_name".into());
    }
    if n == "災害発生年月日" || n == "負傷年月日" || n == "傷病年月日" {
        return Some("accident_date".into());
    }
    if n == "出産予定日" || n == "出産年月日" {
        return Some("delivery_date".into());
    }
    if n == "メールアドレス" || n == "電子メールアドレス" {
        return Some("email".into());
    }
    if n == "担当者氏名" || n == "事務担当者氏名" {
        return Some("contact_name".into());
    }
    if n == "死亡年月日" {
        return Some("death_date".into());
    }
    if n == "社労士登録番号" || n == "提出代行者番号" {
        return Some("agent_registration_number".into());
    }
    if n == "委任者氏名" {
        return Some("delegator_name".into());
    }
    if n == "到達番号" {
        return Some("arrive_id".into());
    }
    if n == "補正通知番号" {
        return Some("correction_id".into());
    }
    if n == "休業日数" {
        return Some("leave_days".into());
    }
    if n == "障害等級" {
        return Some("disability_grade".into());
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

fn resolve_wareki_part(claims: &BTreeMap<String, String>, base_key: &str, part: &str) -> Option<String> {
    let iso = claims.get(base_key)?;
    let (era, wy, m, d) = iso_to_wareki(iso)?;
    let digits: String = iso.chars().filter(char::is_ascii_digit).collect();
    match part {
        "era" => Some(era.to_string()),
        "wareki_year" => Some(format!("{wy:02}")),
        "year" => Some(digits[0..4].to_string()),
        "month" => Some(format!("{m:02}")),
        "day" => Some(format!("{d:02}")),
        _ => None,
    }
}

/// Resolve a VC claim value from flat/nested VC claims, bridging syntax gaps such as:
/// - `full_name` <- `family_name` + `" "` + `given_name`
/// - `address.full` <- `address` or (`address.region` + `address.locality` + `address.street_address`)
/// - `{birth_date, qualification_date, loss_date}.{era, wareki_year, year, month, day}`
pub fn resolve_claim_value(claims: &BTreeMap<String, String>, claim_key: &str) -> Option<String> {
    if let Some(direct) = claims.get(claim_key).filter(|v| !v.trim().is_empty()) {
        return Some(direct.clone());
    }
    if let Some((base, part)) = claim_key.split_once('.')
        && matches!(
            base,
            "birth_date"
                | "qualification_date"
                | "loss_date"
                | "accident_date"
                | "delivery_date"
                | "death_date"
        )
    {
        return resolve_wareki_part(claims, base, part);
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
