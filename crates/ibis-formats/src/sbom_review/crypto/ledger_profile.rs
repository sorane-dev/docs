// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Policy-agnostic, data-driven CBOM migration ledger engine driven by external
//! YAML/JSON profiles (`sorane.cbom.ledger.v1`).
//!
//! No organization-specific deadlines, column layouts, or algorithm registries
//! are hardcoded in Rust: callers supply a `LedgerProfile` YAML defining
//! custom columns, primitive-to-usage mappings, conditional target-date rules,
//! algorithm classification overrides, and `ja`/`en` header localization.

use std::collections::{BTreeMap, BTreeSet};

use ibis_doc_model::{CellValue, Presentation, sheet::Sheet, sheet_calc::sheet_of_slide};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::super::write_workbook;

pub const LEDGER_PROFILE_SCHEMA_V1: &str = "sorane.cbom.ledger.v1";

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProfileColumnDef {
    pub key: String,
    #[serde(default)]
    pub label_ja: Option<String>,
    #[serde(default)]
    pub label_en: Option<String>,
    #[serde(default)]
    pub default_value: Option<String>,
    #[serde(default)]
    pub default_from_primitive: BTreeMap<String, String>,
    #[serde(default)]
    pub carry_forward: bool,
}

impl ProfileColumnDef {
    pub fn header(&self, ja: bool) -> String {
        if ja {
            self.label_ja
                .clone()
                .or_else(|| self.label_en.clone())
                .unwrap_or_else(|| self.key.clone())
        } else {
            self.label_en
                .clone()
                .or_else(|| self.label_ja.clone())
                .unwrap_or_else(|| self.key.clone())
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct TargetDateRule {
    #[serde(default)]
    pub when: BTreeMap<String, String>,
    pub value: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct AlgorithmClassificationRule {
    #[serde(default)]
    pub match_any: Vec<String>,
    pub category: String,
    pub migration_tier: String,
    #[serde(default)]
    pub registry_state: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct LedgerProfile {
    pub schema: String,
    #[serde(default)]
    pub locale: Option<String>,
    #[serde(default)]
    pub columns: Vec<ProfileColumnDef>,
    #[serde(default)]
    pub default_target_dates: Vec<TargetDateRule>,
    #[serde(default)]
    pub algorithm_classification: Vec<AlgorithmClassificationRule>,
}

impl LedgerProfile {
    pub fn from_yaml_str(yaml: &str) -> Result<Self, String> {
        let profile: Self =
            serde_saphyr::from_str(yaml).map_err(|e| format!("LedgerProfile YAML: {e}"))?;
        if profile.schema != LEDGER_PROFILE_SCHEMA_V1 {
            return Err(format!(
                "Expected schema {LEDGER_PROFILE_SCHEMA_V1}, got {:?}",
                profile.schema
            ));
        }
        Ok(profile)
    }

    pub fn is_ja(&self) -> bool {
        self.locale
            .as_deref()
            .is_some_and(|l| l.eq_ignore_ascii_case("ja"))
    }
}

const CORE_PRE_HEADERS_EN: &[&str] = &[
    "BOM reference",
    "Name",
    "Asset type",
    "Primitive",
    "Parameter set",
    "Migration tier",
    "HNDL priority",
];
const CORE_PRE_HEADERS_JA: &[&str] = &[
    "BOM参照",
    "名称",
    "資産種別",
    "プリミティブ",
    "パラメーター",
    "移行区分",
    "HNDL優先度",
];

const CORE_TRACK_HEADERS_EN: &[&str] = &[
    "Owner",
    "Target date",
    "Migration strategy",
    "Status",
    "Rationale",
    "Evidence",
    "Review flag",
];
const CORE_TRACK_HEADERS_JA: &[&str] = &[
    "担当者",
    "目標期限",
    "移行方針",
    "ステータス",
    "判断理由",
    "証拠",
    "確認フラグ",
];

fn classify_with_profile<'a>(
    name: &str,
    primitive: &str,
    param: &str,
    profile: &'a LedgerProfile,
) -> (String, Option<String>, Option<String>, &'static str) {
    let hay = format!("{name} {primitive} {param}").to_ascii_uppercase();
    for rule in &profile.algorithm_classification {
        if rule
            .match_any
            .iter()
            .any(|pat| hay.contains(&pat.to_ascii_uppercase()))
        {
            let hndl = if rule.migration_tier.eq_ignore_ascii_case("Immediate")
                || rule.migration_tier.to_ascii_lowercase().contains("2030")
            {
                "High"
            } else if rule
                .migration_tier
                .eq_ignore_ascii_case("Quantum-resistant")
            {
                "Low"
            } else {
                "Medium"
            };
            return (
                rule.migration_tier.clone(),
                Some(rule.category.clone()),
                rule.registry_state.clone(),
                hndl,
            );
        }
    }
    if hay.contains("ML-KEM") || hay.contains("ML-DSA") || hay.contains("SLH-DSA") {
        ("Quantum-resistant".into(), None, None, "Low")
    } else if hay.contains("SHA-1") || hay.contains("MD5") || hay.contains("3DES") {
        ("Immediate".into(), None, None, "High")
    } else if hay.contains("RSA") || hay.contains("ECDSA") || hay.contains("ECDH") {
        ("Deprecate by 2030".into(), None, None, "High")
    } else {
        ("Review required".into(), None, None, "Medium")
    }
}

fn find_ledger_sheet(book: &Presentation) -> Option<&Sheet> {
    let sheet = book.workbook.as_ref()?.sheets.first()?;
    let id = sheet.slide?;
    book.slides
        .iter()
        .find(|s| s.id == id)
        .and_then(sheet_of_slide)
        .map(AsRef::as_ref)
}

fn build_headers(profile: &LedgerProfile) -> Vec<String> {
    let ja = profile.is_ja();
    let mut headers: Vec<String> = if ja {
        CORE_PRE_HEADERS_JA.iter().map(|s| (*s).to_string()).collect()
    } else {
        CORE_PRE_HEADERS_EN.iter().map(|s| (*s).to_string()).collect()
    };
    for col in &profile.columns {
        headers.push(col.header(ja));
    }
    let track = if ja {
        CORE_TRACK_HEADERS_JA
    } else {
        CORE_TRACK_HEADERS_EN
    };
    headers.extend(track.iter().map(|s| (*s).to_string()));
    headers
}

/// Generate a data-driven CBOM migration plan workbook from a CycloneDX 1.6 CBOM
/// and an external `LedgerProfile`.
pub fn generate_profile_ledger_xlsx(
    cbom_input: (&str, &[u8]),
    profile: &LedgerProfile,
    initial_overrides: &BTreeMap<String, String>,
) -> Result<Vec<u8>, String> {
    generate_or_refresh_profile_ledger(None, cbom_input, profile, initial_overrides)
}

/// Refresh an existing profile-driven migration ledger workbook with a newer CBOM,
/// preserving `Owner`, `Target date`, `Migration strategy`, `Status`, `Rationale`,
/// `Evidence`, and all profile columns marked `carry_forward: true` keyed by `BOM reference`.
pub fn refresh_profile_ledger_xlsx(
    book: &Presentation,
    cbom_input: (&str, &[u8]),
    profile: &LedgerProfile,
) -> Result<Vec<u8>, String> {
    generate_or_refresh_profile_ledger(Some(book), cbom_input, profile, &BTreeMap::new())
}

fn generate_or_refresh_profile_ledger(
    prev_book: Option<&Presentation>,
    cbom_input: (&str, &[u8]),
    profile: &LedgerProfile,
    initial_overrides: &BTreeMap<String, String>,
) -> Result<Vec<u8>, String> {
    let cbom: Value =
        serde_json::from_slice(cbom_input.1).map_err(|e| format!("{}: {e}", cbom_input.0))?;
    let comps = cbom["components"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(&[]);

    let ja = profile.is_ja();
    let headers = build_headers(profile);
    let header_refs: Vec<&str> = headers.iter().map(String::as_str).collect();

    // Extract previous rows keyed by BOM reference
    let mut prev_by_ref: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    if let Some(book) = prev_book
        && let Some(sheet) = find_ledger_sheet(book)
    {
        let mut col_map: BTreeMap<u32, String> = BTreeMap::new();
        for c in sheet.cells_in_rows(0, 0) {
            col_map.insert(c.column, c.text.clone());
        }
        let bom_ref_col = col_map
            .iter()
            .find(|(_, name)| *name == "BOM reference" || *name == "BOM参照")
            .map(|(idx, _)| *idx);
        if let Some(ref_c) = bom_ref_col {
            let row_ids: BTreeSet<u32> = sheet
                .cells
                .iter()
                .filter_map(|c| (c.row > 0).then_some(c.row))
                .collect();
            for r in row_ids {
                let text_at = |c: u32| -> String {
                    sheet.cell(r, c).map_or(String::new(), |cell| match &cell.value {
                        CellValue::Text(s) if cell.formula.is_none() => s.clone(),
                        _ => cell.text.clone(),
                    })
                };
                let bom_ref = text_at(ref_c);
                if bom_ref.is_empty() {
                    continue;
                }
                let mut row_vals = BTreeMap::new();
                for (&c_idx, col_name) in &col_map {
                    row_vals.insert(col_name.clone(), text_at(c_idx));
                }
                prev_by_ref.insert(bom_ref, row_vals);
            }
        }
    }

    let mut rows = Vec::new();
    let mut sys_stats: BTreeMap<String, [usize; 4]> = BTreeMap::new();

    for c in comps {
        if c["type"].as_str() != Some("cryptographic-asset") && c.get("cryptoProperties").is_none() {
            continue;
        }
        let bom_ref = c["bom-ref"].as_str().unwrap_or("").to_string();
        let name = c["name"].as_str().unwrap_or(&bom_ref).to_string();
        let cp = &c["cryptoProperties"];
        let asset_type = cp["assetType"].as_str().unwrap_or("algorithm").to_string();
        let algo = &cp["algorithmProperties"];
        let primitive = algo["primitive"].as_str().unwrap_or("other").to_string();
        let param = algo["parameterSetIdentifier"]
            .as_str()
            .unwrap_or("—")
            .to_string();

        let (tier, cat_opt, reg_opt, hndl) =
            classify_with_profile(&name, &primitive, &param, profile);

        let prev_row = prev_by_ref.remove(&bom_ref);

        // Compute profile column values (key -> value)
        let mut col_vals: BTreeMap<String, String> = BTreeMap::new();
        for col in &profile.columns {
            let hdr = col.header(ja);
            let carried = if col.carry_forward {
                prev_row
                    .as_ref()
                    .and_then(|m| m.get(&hdr))
                    .filter(|s| !s.is_empty())
                    .cloned()
            } else {
                None
            };
            let val = if let Some(v) = carried {
                v
            } else if let Some(ov) = initial_overrides.get(&col.key) {
                ov.clone()
            } else if col.key == "algo_category"
                && let Some(cat) = &cat_opt
            {
                cat.clone()
            } else if col.key == "registry_state"
                && let Some(reg) = &reg_opt
            {
                reg.clone()
            } else if !col.default_from_primitive.is_empty() {
                col.default_from_primitive
                    .get(&primitive)
                    .or_else(|| col.default_from_primitive.get("default"))
                    .cloned()
                    .unwrap_or_default()
            } else {
                col.default_value.clone().unwrap_or_default()
            };
            col_vals.insert(col.key.clone(), val);
        }

        // Compute default Target date from profile rules if not carried forward
        let track_headers = if ja {
            CORE_TRACK_HEADERS_JA
        } else {
            CORE_TRACK_HEADERS_EN
        };
        let get_prev_track = |idx: usize| -> String {
            prev_row
                .as_ref()
                .and_then(|m| m.get(track_headers[idx]))
                .cloned()
                .unwrap_or_default()
        };

        let owner = get_prev_track(0);
        let mut target_date = get_prev_track(1);
        if target_date.is_empty() {
            for rule in &profile.default_target_dates {
                let matches = rule
                    .when
                    .iter()
                    .all(|(k, expected)| col_vals.get(k).is_some_and(|v| v == expected));
                if matches {
                    target_date = rule.value.clone();
                    break;
                }
            }
        }
        let strategy = get_prev_track(2);
        let status = get_prev_track(3);
        let rationale = get_prev_track(4);
        let evidence = get_prev_track(5);
        let review_flag = if prev_row.is_some() {
            if ja { "更新済み・引き継ぎ" } else { "Carried forward" }
        } else if ja {
            "新規検出"
        } else {
            "New asset"
        }
        .to_string();

        // Update System Summary stats
        let sys_name = col_vals
            .get("system_name")
            .filter(|s| !s.is_empty())
            .cloned()
            .unwrap_or_else(|| "(Unassigned)".to_string());
        let st = sys_stats.entry(sys_name).or_insert([0; 4]);
        st[0] += 1;
        if tier != "Quantum-resistant" {
            st[1] += 1;
        }
        if hndl == "High" {
            st[2] += 1;
        }
        if col_vals
            .get("exception_candidate")
            .is_some_and(|v| v == "候補" || v.eq_ignore_ascii_case("yes"))
        {
            st[3] += 1;
        }

        let mut row = vec![
            bom_ref,
            name,
            asset_type,
            primitive,
            param,
            tier,
            hndl.to_string(),
        ];
        for col in &profile.columns {
            row.push(col_vals.get(&col.key).cloned().unwrap_or_default());
        }
        row.extend([
            owner,
            target_date,
            strategy,
            status,
            rationale,
            evidence,
            review_flag,
        ]);
        rows.push(row);
    }

    let summary_rows: Vec<Vec<String>> = sys_stats
        .into_iter()
        .map(|(sys, [total, vuln, hndl_hi, exc])| {
            vec![
                sys,
                total.to_string(),
                vuln.to_string(),
                hndl_hi.to_string(),
                exc.to_string(),
            ]
        })
        .collect();
    let summary_headers: &[&str] = if ja {
        &[
            "システム名",
            "総暗号資産数",
            "量子脆弱資産数",
            "HNDL High 件数",
            "例外候補数",
        ]
    } else {
        &[
            "System Name",
            "Total Crypto Assets",
            "Quantum-Vulnerable",
            "HNDL High",
            "Exception Candidates",
        ]
    };

    let ledger_sheet_name = if ja { "暗号移行計画" } else { "Migration Plan" };
    let summary_sheet_name = if ja { "システム要約" } else { "System Summary" };

    write_workbook([
        (ledger_sheet_name, header_refs.as_slice(), rows),
        (summary_sheet_name, summary_headers, summary_rows),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn generates_and_refreshes_profile_driven_ledger_with_target_dates() {
        let profile_yaml = include_str!("../../../../../docs/templates/pqc-ledger-ds5x1-example.yaml");
        let profile = LedgerProfile::from_yaml_str(profile_yaml).unwrap();

        let cbom_v1 = json!({
            "bomFormat": "CycloneDX",
            "specVersion": "1.6",
            "components": [
                {
                    "type": "cryptographic-asset",
                    "bom-ref": "kex-1",
                    "name": "ECDH P-256",
                    "cryptoProperties": {
                        "assetType": "algorithm",
                        "algorithmProperties": { "primitive": "key-agreement" }
                    }
                },
                {
                    "type": "cryptographic-asset",
                    "bom-ref": "sig-1",
                    "name": "RSA-2048",
                    "cryptoProperties": {
                        "assetType": "algorithm",
                        "algorithmProperties": { "primitive": "signature" }
                    }
                },
                {
                    "type": "cryptographic-asset",
                    "bom-ref": "pqc-1",
                    "name": "ML-KEM-768",
                    "cryptoProperties": {
                        "assetType": "algorithm",
                        "algorithmProperties": { "primitive": "kem" }
                    }
                }
            ]
        })
        .to_string();

        let mut overrides = BTreeMap::new();
        overrides.insert("system_name".into(), "申請ポータル".into());
        overrides.insert("critical_system".into(), "該当".into());

        let xlsx1 =
            generate_profile_ledger_xlsx(("v1.cdx.json", cbom_v1.as_bytes()), &profile, &overrides)
                .unwrap();
        let opened1 = crate::open(xlsx1).unwrap();
        let sheet1 = find_ledger_sheet(&opened1.presentation).unwrap();
        let headers = build_headers(&profile);
        let target_col = headers.iter().position(|h| h == "目標期限").unwrap() as u32;
        let cat_col = headers.iter().position(|h| h == "CRYPTREC 区分").unwrap() as u32;

        assert_eq!(sheet1.cell(1, target_col).unwrap().text, "2030-12-31");
        assert_eq!(sheet1.cell(2, target_col).unwrap().text, "2031-12-31");
        assert_eq!(sheet1.cell(3, cat_col).unwrap().text, "PQC リスト");

        // Refresh with updated CBOM: verify carry-forward works keyed by bom-ref
        let xlsx2 = refresh_profile_ledger_xlsx(
            &opened1.presentation,
            ("v2.cdx.json", cbom_v1.as_bytes()),
            &profile,
        )
        .unwrap();
        let opened2 = crate::open(xlsx2).unwrap();
        let sheet2 = find_ledger_sheet(&opened2.presentation).unwrap();
        let sys_col = headers.iter().position(|h| h == "システム名").unwrap() as u32;
        assert_eq!(sheet2.cell(1, sys_col).unwrap().text, "申請ポータル");
        assert_eq!(sheet2.cell(1, target_col).unwrap().text, "2030-12-31");
        assert_eq!(
            opened2.presentation.workbook.as_ref().unwrap().sheets[1].name,
            "システム要約"
        );
    }
}
