// SPDX-License-Identifier: AGPL-3.0-only
//! Offline PQC migration risk classification (NIST IR 8547 / CNSA 2.0 / CRYPTREC)
//! and carry-forward migration review ledger for CycloneDX CBOMs.

use super::super::{
    Row, Table, comparison_input_artifacts, component_tree, inventory, parse, write_workbook,
};
use super::{CryptoInventory, collect};
use ibis_doc_model::{CellValue, Presentation, sheet::Sheet, sheet_calc::sheet_of_slide};
use std::collections::{BTreeMap, BTreeSet};

const LEDGER_SHEET: &str = "Migration ledger";
const REFERENCE_SOURCE: &str = "BOM reference source";
const DECLARED_REFERENCE: &str = "Declared";

pub const LEDGER_COLUMNS: &[&str] = &[
    "BOM reference",
    "Name",
    "Asset type",
    "OID",
    "Primitive",
    "Parameter set",
    "Migration tier",
    "HNDL priority",
    "NIST quantum level",
    "Assessment rationale",
    "Affected systems",
    "Owner",
    "Target date",
    "Migration strategy",
    "Status",
    "Rationale",
    "Evidence",
    "Review flag",
    "Previous tier",
    "Asset signature",
    REFERENCE_SOURCE,
];

const TRACKING_COLUMNS: [&str; 6] = [
    "Owner",
    "Target date",
    "Migration strategy",
    "Status",
    "Rationale",
    "Evidence",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum MigrationTier {
    Immediate,
    DeprecateBy2030,
    TransitionHybrid,
    QuantumResistant,
    ReviewRequired,
}

impl MigrationTier {
    pub fn label(self) -> &'static str {
        match self {
            Self::Immediate => "Immediate",
            Self::DeprecateBy2030 => "Deprecate by 2030",
            Self::TransitionHybrid => "Transition / Hybrid",
            Self::QuantumResistant => "Quantum-resistant",
            Self::ReviewRequired => "Review required",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HndlPriority {
    High,
    Medium,
    Low,
    ManualReview,
}

impl HndlPriority {
    pub fn label(self) -> &'static str {
        match self {
            Self::High => "High",
            Self::Medium => "Medium",
            Self::Low => "Low",
            Self::ManualReview => "Manual review",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Assessment {
    pub tier: MigrationTier,
    pub hndl: HndlPriority,
    pub rationale: String,
}

/// Column indices matching `super::ASSET_COLUMNS`.
const COL_NAME: usize = 0;
const COL_ASSET_TYPE: usize = 1;
const COL_BOM_REF: usize = 2;
const COL_OID: usize = 4;
const COL_PRIMITIVE: usize = 5;
const COL_PARAM_SET: usize = 6;
const COL_CURVE: usize = 7;
const COL_CLASSICAL_BITS: usize = 8;
const COL_QUANTUM_LEVEL: usize = 9;
const COL_PROTOCOL: usize = 10;
const COL_PROTOCOL_VERSION: usize = 11;
const COL_SIG_ALG_REF: usize = 15;
const COL_PUBKEY_REF: usize = 16;
const COL_MATERIAL_ALG_REF: usize = 18;

fn is_hndl_confidentiality_asset(row: &Row) -> bool {
    let primitive = row[COL_PRIMITIVE].to_ascii_lowercase();
    let asset_type = row[COL_ASSET_TYPE].to_ascii_lowercase();
    let protocol = row[COL_PROTOCOL].to_ascii_lowercase();
    matches!(
        primitive.as_str(),
        "kem" | "key-agree" | "pke" | "ae" | "block-cipher" | "stream-cipher"
    ) || asset_type == "protocol"
        || protocol.contains("tls")
        || protocol.contains("ssh")
        || protocol.contains("ipsec")
        || protocol.contains("ike")
}

fn classify_direct(row: &Row) -> Assessment {
    let name = row[COL_NAME].to_ascii_lowercase();
    let asset_type = row[COL_ASSET_TYPE].to_ascii_lowercase();
    let oid = row[COL_OID].as_str();
    let primitive = row[COL_PRIMITIVE].to_ascii_lowercase();
    let param = row[COL_PARAM_SET].to_ascii_lowercase();
    let curve = row[COL_CURVE].to_ascii_lowercase();
    let classical_bits: Option<u32> = row[COL_CLASSICAL_BITS].parse().ok();
    let quantum_level: Option<u32> = row[COL_QUANTUM_LEVEL].parse().ok();
    let protocol = row[COL_PROTOCOL].to_ascii_lowercase();
    let protocol_version = row[COL_PROTOCOL_VERSION].to_ascii_lowercase();

    let hndl_for = |tier: MigrationTier| match tier {
        MigrationTier::Immediate | MigrationTier::DeprecateBy2030 => {
            if is_hndl_confidentiality_asset(row) {
                HndlPriority::High
            } else {
                HndlPriority::Medium
            }
        }
        MigrationTier::TransitionHybrid | MigrationTier::QuantumResistant => HndlPriority::Low,
        MigrationTier::ReviewRequired => HndlPriority::ManualReview,
    };

    // 1. Immediate replacement: broken / legacy weak hashes, ciphers, protocols, or short keys.
    let legacy_protocol = (protocol.contains("ssl") && !protocol_version.is_empty())
        || (protocol.contains("tls")
            && matches!(protocol_version.as_str(), "1.0" | "1.1" | "1" | "sslv3"));
    if legacy_protocol {
        return Assessment {
            tier: MigrationTier::Immediate,
            hndl: HndlPriority::High,
            rationale: format!(
                "Deprecated transport protocol ({} {}); immediate upgrade required",
                row[COL_PROTOCOL], row[COL_PROTOCOL_VERSION]
            ),
        };
    }

    let is_legacy_weak = matches!(
        oid,
        "1.2.840.113549.2.5"
            | "1.3.14.3.2.26"
            | "1.2.840.113549.1.1.4"
            | "1.2.840.113549.1.1.5"
            | "1.2.840.10045.4.1"
    ) || name.contains("md5")
        || name.contains("sha-1")
        || name.contains("sha1")
        || name.contains("rc4")
        || name.contains("3des")
        || name.contains("des-ede")
        || name == "des"
        || name.contains("dsa-1024")
        || name.contains("rsa-1024")
        || name.contains("rsa1024")
        || classical_bits.is_some_and(|bits| bits > 0 && bits < 112);
    if is_legacy_weak {
        return Assessment {
            tier: MigrationTier::Immediate,
            hndl: hndl_for(MigrationTier::Immediate),
            rationale:
                "Weak legacy algorithm or < 112-bit security; NIST/CRYPTREC immediate replacement"
                    .into(),
        };
    }

    // 2. Hybrid / transition algorithms (classical + PQC).
    let is_hybrid = name.contains("hybrid")
        || name.contains("composite")
        || name.contains("catalyst")
        || name.contains("x25519mlkem")
        || name.contains("secp256r1mlkem")
        || name.contains("secp384r1mlkem")
        || name.contains("mldsa44-rsa")
        || name.contains("mldsa44-ecdsa")
        || name.contains("mldsa44-ed25519")
        || name.contains("mldsa65-rsa")
        || name.contains("mldsa65-ecdsa")
        || name.contains("mldsa65-ed25519")
        || name.contains("mldsa87-ecdsa")
        || name.contains("mldsa87-ed448")
        || oid.starts_with("1.3.6.1.5.5.7.6.37")
        || oid.starts_with("1.3.6.1.5.5.7.6.38")
        || oid.starts_with("1.3.6.1.5.5.7.6.39")
        || oid.starts_with("1.3.6.1.5.5.7.6.4")
        || oid.starts_with("1.3.6.1.5.5.7.6.5");
    if is_hybrid {
        return Assessment {
            tier: MigrationTier::TransitionHybrid,
            hndl: HndlPriority::Low,
            rationale: "Hybrid classical + PQC transition algorithm".into(),
        };
    }

    // 3. Post-quantum public-key algorithms (FIPS 203/204/205, stateful hash-based).
    let is_pqc = name.contains("ml-dsa")
        || name.contains("mldsa")
        || name.contains("ml-kem")
        || name.contains("mlkem")
        || name.contains("slh-dsa")
        || name.contains("slhdsa")
        || name.contains("fn-dsa")
        || name.contains("falcon")
        || name.contains("dilithium")
        || name.contains("kyber")
        || name.contains("sphincs")
        || name.contains("lms")
        || name.contains("hss")
        || name.contains("xmss")
        || oid.starts_with("2.16.840.1.101.3.4.3.17")
        || oid.starts_with("2.16.840.1.101.3.4.3.18")
        || oid.starts_with("2.16.840.1.101.3.4.3.19")
        || oid.starts_with("2.16.840.1.101.3.4.3.2")
        || oid.starts_with("2.16.840.1.101.3.4.3.3")
        || oid.starts_with("2.16.840.1.101.3.4.4.");
    if is_pqc {
        return Assessment {
            tier: MigrationTier::QuantumResistant,
            hndl: HndlPriority::Low,
            rationale: "Post-quantum algorithm (NIST PQC / hash-based signature)".into(),
        };
    }

    // 4. Quantum-vulnerable classical public-key algorithms (NIST IR 8547 deprecates by 2030).
    let is_classical_pk = name.contains("rsa")
        || name.contains("ecdsa")
        || name.contains("ecdh")
        || name.contains("ed25519")
        || name.contains("ed448")
        || name.contains("x25519")
        || name.contains("x448")
        || name.contains("dh-")
        || name.contains("diffie-hellman")
        || curve.contains("256")
        || curve.contains("384")
        || curve.contains("521")
        || curve.contains("25519")
        || curve.contains("448")
        || matches!(
            oid,
            "1.2.840.113549.1.1.1"
                | "1.2.840.113549.1.1.10"
                | "1.2.840.113549.1.1.11"
                | "1.2.840.113549.1.1.12"
                | "1.2.840.113549.1.1.13"
                | "1.2.840.10045.2.1"
                | "1.2.840.10045.4.3.2"
                | "1.2.840.10045.4.3.3"
                | "1.2.840.10045.4.3.4"
                | "1.3.101.110"
                | "1.3.101.111"
                | "1.3.101.112"
                | "1.3.101.113"
        );
    if is_classical_pk {
        let tier = MigrationTier::DeprecateBy2030;
        return Assessment {
            tier,
            hndl: hndl_for(tier),
            rationale:
                "Quantum-vulnerable classical public-key algorithm; NIST IR 8547 deprecates by 2030"
                    .into(),
        };
    }

    // 5. Quantum-resistant symmetric ciphers, hashes, MACs, KDFs.
    let is_strong_symmetric_or_hash = name.contains("aes-256")
        || name.contains("aes256")
        || (name.contains("aes") && param == "256")
        || name.contains("chacha20")
        || name.contains("sha-256")
        || name.contains("sha256")
        || name.contains("sha-384")
        || name.contains("sha384")
        || name.contains("sha-512")
        || name.contains("sha512")
        || name.contains("sha3")
        || name.contains("shake")
        || name.contains("blake2")
        || name.contains("blake3")
        || matches!(
            oid,
            "2.16.840.1.101.3.4.2.1"
                | "2.16.840.1.101.3.4.2.2"
                | "2.16.840.1.101.3.4.2.3"
                | "2.16.840.1.101.3.4.2.8"
                | "2.16.840.1.101.3.4.2.9"
                | "2.16.840.1.101.3.4.2.10"
                | "2.16.840.1.101.3.4.2.11"
                | "2.16.840.1.101.3.4.2.12"
        )
        || quantum_level.is_some_and(|level| level >= 1);
    if is_strong_symmetric_or_hash {
        return Assessment {
            tier: MigrationTier::QuantumResistant,
            hndl: HndlPriority::Low,
            rationale: "Quantum-resistant symmetric/hash strength or NIST quantum level >= 1"
                .into(),
        };
    }

    // AES-128: acceptable short-term, often upgraded to AES-256 for CNSA 2.0 / Grover margin.
    if name.contains("aes-128")
        || name.contains("aes128")
        || (name.contains("aes") && param == "128")
    {
        return Assessment {
            tier: MigrationTier::ReviewRequired,
            hndl: HndlPriority::Medium,
            rationale: "AES-128 symmetric cipher; evaluate upgrade to AES-256 for CNSA 2.0 margin"
                .into(),
        };
    }

    // Fallback for certificates, materials, protocols, or underspecified assets.
    let detail = if asset_type == "protocol" {
        "Protocol entry without cipher/KEM detail; confirm negotiated key exchange and certificates"
    } else if matches!(
        asset_type.as_str(),
        "certificate" | "related-crypto-material"
    ) {
        "Container asset without resolved algorithm reference; inspect linked key/signature algorithm"
    } else if matches!(primitive.as_str(), "signature" | "key-agree" | "pke") {
        "Asymmetric primitive with unspecified algorithm; verify classical vs PQC parameters"
    } else {
        "Insufficient algorithm metadata in CBOM; confirm algorithm and key size manually"
    };
    Assessment {
        tier: MigrationTier::ReviewRequired,
        hndl: HndlPriority::ManualReview,
        rationale: detail.into(),
    }
}

/// Evaluate all assets in a CBOM, resolving certificate/material algorithm references
/// to their target algorithm's assessment when available.
fn assess_inventory(inv: &CryptoInventory) -> Vec<Assessment> {
    let direct: Vec<Assessment> = inv.assets.iter().map(classify_direct).collect();
    let by_ref: BTreeMap<&str, usize> = inv
        .assets
        .iter()
        .enumerate()
        .filter(|(_, row)| !row[COL_BOM_REF].is_empty())
        .map(|(idx, row)| (row[COL_BOM_REF].as_str(), idx))
        .collect();

    inv.assets
        .iter()
        .enumerate()
        .map(|(idx, row)| {
            let base = &direct[idx];
            if base.tier != MigrationTier::ReviewRequired {
                return base.clone();
            }
            let refs = [
                row[COL_SIG_ALG_REF].as_str(),
                row[COL_PUBKEY_REF].as_str(),
                row[COL_MATERIAL_ALG_REF].as_str(),
            ];
            let mut worst: Option<(&str, &Assessment)> = None;
            for target_ref in refs.into_iter().filter(|r| !r.is_empty()) {
                if let Some(&target_idx) = by_ref.get(target_ref) {
                    let target = &direct[target_idx];
                    if target.tier != MigrationTier::ReviewRequired {
                        let replace = match worst {
                            None => true,
                            Some((_, prev)) => target.tier < prev.tier,
                        };
                        if replace {
                            worst = Some((target_ref, target));
                        }
                    }
                }
            }
            if let Some((target_ref, target)) = worst {
                Assessment {
                    tier: target.tier,
                    hndl: target.hndl,
                    rationale: format!("Via [{target_ref}]: {}", target.rationale),
                }
            } else {
                base.clone()
            }
        })
        .collect()
}

fn asset_signature(row: &Row) -> String {
    [
        row[COL_NAME].as_str(),
        row[COL_ASSET_TYPE].as_str(),
        row[COL_OID].as_str(),
        row[COL_PRIMITIVE].as_str(),
        row[COL_PARAM_SET].as_str(),
        row[COL_CURVE].as_str(),
        row[COL_CLASSICAL_BITS].as_str(),
        row[COL_QUANTUM_LEVEL].as_str(),
        row[COL_SIG_ALG_REF].as_str(),
        row[COL_PUBKEY_REF].as_str(),
        row[COL_MATERIAL_ALG_REF].as_str(),
    ]
    .join("|")
}

fn affected_systems_by_asset(inv: &CryptoInventory) -> BTreeMap<String, String> {
    let all_refs: BTreeSet<String> = inv
        .assets
        .iter()
        .map(|row| row[COL_BOM_REF].clone())
        .filter(|r| !r.is_empty())
        .collect();
    if all_refs.is_empty() {
        return BTreeMap::new();
    }
    let (paths, _) = super::impact::rows(&[("CBOM", inv)], &all_refs);
    let mut by_asset: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for path in paths {
        // path: [Snapshot, Asset ref, Asset, Dependent ref, Dependent, Dependent type, Hops, Path]
        if matches!(path[5].as_str(), "application" | "service") {
            let label = if path[4].is_empty() {
                path[3].clone()
            } else {
                format!("{} [{}]", path[4], path[3])
            };
            by_asset.entry(path[1].clone()).or_default().insert(label);
        }
    }
    by_asset
        .into_iter()
        .map(|(k, v)| (k, v.into_iter().collect::<Vec<_>>().join(" · ")))
        .collect()
}

#[derive(Default)]
struct PreviousLedgerEntry {
    name: String,
    asset_type: String,
    oid: String,
    primitive: String,
    param_set: String,
    quantum_level: String,
    previous_tier: String,
    previous_signature: String,
    tracking: [String; TRACKING_COLUMNS.len()],
}

fn ledger_sheet(book: &Presentation) -> Option<&Sheet> {
    let sheet = book
        .workbook
        .as_ref()?
        .sheets
        .iter()
        .find(|sheet| sheet.name == LEDGER_SHEET)?;
    let id = sheet.slide?;
    book.slides
        .iter()
        .find(|slide| slide.id == id)
        .and_then(sheet_of_slide)
        .map(AsRef::as_ref)
}

fn header_col(sheet: &Sheet, name: &str) -> Option<u32> {
    sheet
        .cells_in_rows(0, 0)
        .iter()
        .find(|cell| cell.text == name)
        .map(|cell| cell.column)
}

pub fn can_refresh_migration_ledger(book: &Presentation) -> bool {
    ledger_sheet(book).is_some_and(|sheet| {
        let has = |name| header_col(sheet, name).is_some();
        ["BOM reference", "Name", "Migration tier", "Review flag"]
            .into_iter()
            .all(has)
            && TRACKING_COLUMNS.into_iter().all(has)
    })
}

// Earlier ledgers did not record whether the displayed reference came
// from the file or was synthesized from the row position.
fn could_be_legacy_position(reference: &str) -> bool {
    reference.strip_prefix("unreferenced-").is_some_and(|suffix| {
        suffix.as_bytes().first().copied().is_some_and(|first| matches!(first, b'1'..=b'9'))
            && suffix.bytes().all(|byte| byte.is_ascii_digit())
    })
}

fn read_previous_ledger(
    book: &Presentation,
) -> Result<BTreeMap<String, PreviousLedgerEntry>, String> {
    let sheet = ledger_sheet(book)
        .filter(|_| can_refresh_migration_ledger(book))
        .ok_or("Expected a CBOM migration ledger workbook")?;
    let col = |name| header_col(sheet, name);
    let ref_col = col("BOM reference").unwrap();
    let name_col = col("Name").unwrap();
    let type_col = col("Asset type");
    let oid_col = col("OID");
    let prim_col = col("Primitive");
    let param_col = col("Parameter set");
    let qlevel_col = col("NIST quantum level");
    let tier_col = col("Migration tier").unwrap();
    let sig_col = col("Asset signature");
    let reference_source_col = col(REFERENCE_SOURCE);
    let tracking_cols = TRACKING_COLUMNS.map(col);

    let rows: BTreeSet<_> = sheet
        .cells
        .iter()
        .filter_map(|cell| (cell.row > 0).then_some(cell.row))
        .collect();
    let mut entries = BTreeMap::new();
    for row in rows {
        let text = |column: u32| -> String {
            sheet
                .cell(row, column)
                .map_or(String::new(), |cell| match &cell.value {
                    CellValue::Text(value) if cell.formula.is_none() => value.clone(),
                    _ => cell.text.clone(),
                })
        };
        let opt_text = |column: Option<u32>| column.map(text).unwrap_or_default();
        let bom_ref = text(ref_col);
        let tracking = tracking_cols.map(opt_text);
        if bom_ref.trim().is_empty()
            && text(name_col).is_empty()
            && tracking.iter().all(String::is_empty)
        {
            continue;
        }
        let declared = reference_source_col.map_or_else(
            || !could_be_legacy_position(&bom_ref),
            |column| text(column) == DECLARED_REFERENCE,
        );
        if bom_ref.trim().is_empty() || !declared {
            return Err(format!(
                "Migration ledger row {} has no verified bom-ref; keep this workbook and regenerate from a CBOM with stable references",
                row + 1
            ));
        }
        let entry = PreviousLedgerEntry {
            name: text(name_col),
            asset_type: opt_text(type_col),
            oid: opt_text(oid_col),
            primitive: opt_text(prim_col),
            param_set: opt_text(param_col),
            quantum_level: opt_text(qlevel_col),
            previous_tier: text(tier_col),
            previous_signature: opt_text(sig_col),
            tracking,
        };
        if entries.insert(bom_ref, entry).is_some() {
            return Err(format!(
                "Migration ledger row {} repeats a BOM reference",
                row + 1
            ));
        }
    }
    Ok(entries)
}

fn load_cbom(input: (&str, &[u8])) -> Result<CryptoInventory, String> {
    let doc = parse(input)?;
    inventory(&doc)?;
    let items = component_tree(&doc)?;
    let mut refs = BTreeSet::new();
    for (component, _) in &items {
        if let Some(reference) = component["bom-ref"]
            .as_str()
            .filter(|value| !value.is_empty())
            && !refs.insert(reference)
        {
            return Err(format!("duplicate BOM reference {reference}"));
        }
    }
    collect(&doc, &items, true)
}

fn build_workbook(
    input: (&str, &[u8]),
    mut previous: BTreeMap<String, PreviousLedgerEntry>,
    updating: bool,
) -> Result<Vec<u8>, String> {
    let inv = load_cbom(input).map_err(|err| format!("{}: {err}", input.0))?;
    if updating && let Some(row) = inv.assets.iter().find(|row| row[COL_BOM_REF].trim().is_empty()) {
        return Err(format!(
            "{}: CBOM asset {:?} has no bom-ref; provide stable references before refreshing",
            input.0, row[COL_NAME]
        ));
    }
    let assessments = assess_inventory(&inv);
    let systems = affected_systems_by_asset(&inv);

    let mut tier_counts: BTreeMap<&'static str, usize> = BTreeMap::new();
    let mut high_hndl_count = 0usize;
    let mut ledger_rows = Vec::new();

    for (row, assessment) in inv.assets.iter().zip(&assessments) {
        *tier_counts.entry(assessment.tier.label()).or_default() += 1;
        if assessment.hndl == HndlPriority::High {
            high_hndl_count += 1;
        }
        let has_ref = !row[COL_BOM_REF].trim().is_empty();
        let bom_ref = if has_ref { row[COL_BOM_REF].clone() } else { String::new() };
        let signature = asset_signature(row);
        let affected = systems.get(&bom_ref).cloned().unwrap_or_default();

        let (tracking, review_flag, prev_tier) = if updating {
            if let Some(prev) = previous.remove(&bom_ref) {
                let changed = (!prev.previous_signature.is_empty()
                    && prev.previous_signature != signature)
                    || prev.previous_tier != assessment.tier.label();
                let flag = if changed {
                    "Re-verify (asset changed)".to_owned()
                } else {
                    String::new()
                };
                (prev.tracking, flag, prev.previous_tier)
            } else {
                (Default::default(), "New asset".to_owned(), String::new())
            }
        } else {
            let flag = if has_ref { "" } else { "Missing bom-ref" };
            (Default::default(), flag.into(), String::new())
        };

        let mut out = vec![
            bom_ref,
            row[COL_NAME].clone(),
            row[COL_ASSET_TYPE].clone(),
            row[COL_OID].clone(),
            row[COL_PRIMITIVE].clone(),
            row[COL_PARAM_SET].clone(),
            assessment.tier.label().into(),
            assessment.hndl.label().into(),
            row[COL_QUANTUM_LEVEL].clone(),
            assessment.rationale.clone(),
            affected,
        ];
        out.extend(tracking);
        out.extend([
            review_flag,
            prev_tier,
            signature,
            if has_ref { DECLARED_REFERENCE } else { "Missing" }.into(),
        ]);
        ledger_rows.push(out);
    }

    if updating {
        for (bom_ref, prev) in previous {
            let has_user_notes = prev.tracking.iter().any(|v| !v.is_empty());
            if !has_user_notes && prev.previous_tier == "Removed" {
                continue;
            }
            let mut out = vec![
                bom_ref,
                prev.name,
                prev.asset_type,
                prev.oid,
                prev.primitive,
                prev.param_set,
                "Removed".into(),
                HndlPriority::Low.label().into(),
                prev.quantum_level,
                "Asset no longer present in the latest CBOM".into(),
                String::new(),
            ];
            out.extend(prev.tracking);
            out.extend([
                "Removed from CBOM".into(),
                prev.previous_tier,
                prev.previous_signature,
                DECLARED_REFERENCE.into(),
            ]);
            ledger_rows.push(out);
        }
    }

    let summary_rows = vec![
        vec![
            MigrationTier::Immediate.label().into(),
            tier_counts
                .get(MigrationTier::Immediate.label())
                .copied()
                .unwrap_or(0)
                .to_string(),
        ],
        vec![
            MigrationTier::DeprecateBy2030.label().into(),
            tier_counts
                .get(MigrationTier::DeprecateBy2030.label())
                .copied()
                .unwrap_or(0)
                .to_string(),
        ],
        vec![
            MigrationTier::TransitionHybrid.label().into(),
            tier_counts
                .get(MigrationTier::TransitionHybrid.label())
                .copied()
                .unwrap_or(0)
                .to_string(),
        ],
        vec![
            MigrationTier::QuantumResistant.label().into(),
            tier_counts
                .get(MigrationTier::QuantumResistant.label())
                .copied()
                .unwrap_or(0)
                .to_string(),
        ],
        vec![
            MigrationTier::ReviewRequired.label().into(),
            tier_counts
                .get(MigrationTier::ReviewRequired.label())
                .copied()
                .unwrap_or(0)
                .to_string(),
        ],
        vec![
            "High HNDL priority (subset)".into(),
            high_hndl_count.to_string(),
        ],
        vec!["Total assessed assets".into(), inv.assets.len().to_string()],
    ];

    let tables: Vec<Table> = vec![
        (LEDGER_SHEET, LEDGER_COLUMNS, ledger_rows),
        ("Migration summary", &["Category", "Count"], summary_rows),
        comparison_input_artifacts([("CBOM", input)]),
        (
            "Assessment notes",
            &["Topic", "Details"],
            vec![
                vec![
                    "Policy baseline".into(),
                    "Offline classification aligned with NIST IR 8547, CNSA 2.0, and CRYPTREC transition guidance.".into(),
                ],
                vec![
                    "HNDL priority".into(),
                    "Flags key-exchange, KEM, public-key encryption, cipher, and transport protocol assets vulnerable to Harvest Now, Decrypt Later.".into(),
                ],
                vec![
                    "Carry-forward review".into(),
                    "Owner, Target date, Migration strategy, Status, Rationale, and Evidence are preserved across refreshes keyed by stable CBOM bom-ref values. Assets without a reference can be assessed, but cannot be matched on refresh; keep the previous workbook for manual review.".into(),
                ],
                vec![
                    "Scope boundary".into(),
                    "Classification is derived solely from declared CBOM metadata. Runtime cipher negotiation, key lifecycles, and compliance exemptions must be verified separately.".into(),
                ],
            ],
        ),
    ];
    write_workbook(tables)
}

/// Generate a fresh CBOM PQC migration assessment and review ledger workbook.
pub fn migration_ledger_xlsx(input: (&str, &[u8])) -> Result<Vec<u8>, String> {
    build_workbook(input, BTreeMap::new(), false)
}

/// Refresh an existing CBOM migration ledger workbook against a newer CBOM snapshot,
/// preserving review columns and flagging new, changed, or removed assets.
pub fn refresh_migration_ledger_xlsx(
    book: &Presentation,
    input: (&str, &[u8]),
) -> Result<Vec<u8>, String> {
    let previous = read_previous_ledger(book)?;
    build_workbook(input, previous, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sheet_by_name<'a>(book: &'a Presentation, name: &str) -> &'a Sheet {
        let tab = book
            .workbook
            .as_ref()
            .unwrap()
            .sheets
            .iter()
            .find(|s| s.name == name)
            .unwrap();
        sheet_of_slide(book.slide(tab.slide.unwrap()).unwrap()).unwrap()
    }

    #[test]
    fn classifies_payment_before_and_carries_forward_to_after() {
        let before = include_bytes!("../../../../../test/fixtures/cbom/payment-before.cdx.json");
        let after = include_bytes!("../../../../../test/fixtures/cbom/payment-after.cdx.json");

        let initial_bytes = migration_ledger_xlsx(("before.cdx.json", before)).unwrap();
        let opened = crate::open(initial_bytes).unwrap();
        assert!(can_refresh_migration_ledger(&opened.presentation));

        // Verify classification of RSA-2048 and certificate referencing RSA-2048.
        let sheet = sheet_by_name(&opened.presentation, LEDGER_SHEET);
        let find_row = |s: &Sheet, bom_ref: &str| {
            (1..20)
                .find(|&r| s.cell(r, 0).is_some_and(|c| c.text == bom_ref))
                .expect("expected BOM ref row")
        };
        let rsa_row = find_row(sheet, "rsa");
        assert_eq!(sheet.cell(rsa_row, 6).unwrap().text, "Deprecate by 2030");
        let cert_row = find_row(sheet, "cert");
        assert_eq!(sheet.cell(cert_row, 6).unwrap().text, "Deprecate by 2030");
        assert!(sheet.cell(cert_row, 9).unwrap().text.contains("Via [rsa]"));

        // Simulate reviewer filling Owner and Migration strategy on `cert` and `rsa` and saving.
        let mut edited_rows: Vec<Row> = (1..=4)
            .filter_map(|r| {
                sheet.cell(r, 0)?;
                Some(
                    (0..LEDGER_COLUMNS.len() as u32)
                        .map(|c| {
                            sheet
                                .cell(r, c)
                                .map(|cell| cell.text.clone())
                                .unwrap_or_default()
                        })
                        .collect::<Vec<_>>(),
                )
            })
            .collect();
        for row in &mut edited_rows {
            if row[0] == "cert" {
                row[11] = "Alice".into();
                row[13] = "Migrate to ML-DSA-65".into();
            } else if row[0] == "rsa" {
                row[11] = "Bob".into();
            }
        }
        let edited_bytes = write_workbook([(LEDGER_SHEET, LEDGER_COLUMNS, edited_rows)]).unwrap();
        let edited = crate::open(edited_bytes).unwrap();

        // Refresh against `payment-after.cdx.json` (RSA removed, ML-DSA-65 added, cert updated).
        let refreshed_bytes =
            refresh_migration_ledger_xlsx(&edited.presentation, ("after.cdx.json", after)).unwrap();
        let refreshed = crate::open(refreshed_bytes).unwrap();
        let sheet2 = sheet_by_name(&refreshed.presentation, LEDGER_SHEET);

        // `cert` now resolves to ML-DSA-65 (Quantum-resistant), keeps Owner="Alice", and gets flagged.
        let cert2 = find_row(sheet2, "cert");
        assert_eq!(sheet2.cell(cert2, 6).unwrap().text, "Quantum-resistant");
        assert_eq!(sheet2.cell(cert2, 11).unwrap().text, "Alice");
        assert_eq!(sheet2.cell(cert2, 13).unwrap().text, "Migrate to ML-DSA-65");
        assert_eq!(
            sheet2.cell(cert2, 17).unwrap().text,
            "Re-verify (asset changed)"
        );
        assert_eq!(sheet2.cell(cert2, 18).unwrap().text, "Deprecate by 2030");

        // `ml-dsa` is flagged as New asset and classified as Quantum-resistant.
        let mldsa2 = find_row(sheet2, "ml-dsa");
        assert_eq!(sheet2.cell(mldsa2, 6).unwrap().text, "Quantum-resistant");
        assert_eq!(sheet2.cell(mldsa2, 17).unwrap().text, "New asset");

        // `rsa` was removed from CBOM, but Bob's review record is preserved.
        let rsa2 = find_row(sheet2, "rsa");
        assert_eq!(sheet2.cell(rsa2, 6).unwrap().text, "Removed");
        assert_eq!(sheet2.cell(rsa2, 11).unwrap().text, "Bob");
        assert_eq!(sheet2.cell(rsa2, 17).unwrap().text, "Removed from CBOM");
    }

    #[test]
    fn refresh_rejects_snapshots_without_stable_asset_references() {
        fn snapshot(assets: &[(&str, Option<&str>)]) -> Vec<u8> {
            let components: Vec<_> = assets.iter().map(|(name, reference)| {
                let mut asset = serde_json::json!({
                    "type": "cryptographic-asset",
                    "name": name,
                    "cryptoProperties": {
                        "assetType": "algorithm",
                        "algorithmProperties": { "primitive": "signature" }
                    }
                });
                if let Some(reference) = reference {
                    asset["bom-ref"] = serde_json::json!(reference);
                }
                asset
            }).collect();
            serde_json::to_vec(&serde_json::json!({
                "bomFormat": "CycloneDX", "specVersion": "1.6", "version": 1,
                "components": components
            })).unwrap()
        }

        let before = snapshot(&[("Signing", None), ("Transport", None)]);
        let after = snapshot(&[("Transport", None), ("Signing", None)]);
        let stable = snapshot(&[("Signing", Some("sign")), ("Transport", Some("transport"))]);
        let before_book = crate::open(migration_ledger_xlsx(("before.json", &before)).unwrap()).unwrap();
        let before_sheet = sheet_by_name(&before_book.presentation, LEDGER_SHEET);
        let mut rows: Vec<Row> = (1..=2).map(|r| {
            (0..LEDGER_COLUMNS.len() as u32)
                .map(|c| before_sheet.cell(r, c).map_or(String::new(), |cell| cell.text.clone()))
                .collect()
        }).collect();
        rows[0][11] = "Reviewer for Signing".into();
        rows[0][16] = "Signing evidence".into();
        let saved = write_workbook([(LEDGER_SHEET, LEDGER_COLUMNS, rows)]).unwrap();
        let edited = crate::open(saved).unwrap();
        match refresh_migration_ledger_xlsx(&edited.presentation, ("after.json", &after)) {
            Err(error) => assert!(error.contains("bom-ref"), "{error}"),
            Ok(bytes) => {
                let mixed = crate::open(bytes).unwrap();
                let sheet = sheet_by_name(&mixed.presentation, LEDGER_SHEET);
                panic!("refresh should reject unidentified assets, got first asset {:?}, owner {:?}, evidence {:?}",
                    sheet.cell(1, 1).map(|c| &c.text),
                    sheet.cell(1, 11).map(|c| &c.text),
                    sheet.cell(1, 16).map(|c| &c.text));
            }
        }
        let new_error = refresh_migration_ledger_xlsx(&edited.presentation, ("stable.json", &stable))
            .expect_err("a previously unidentified ledger cannot refresh");
        assert!(new_error.contains("bom-ref"), "{new_error}");
        let stable_book = crate::open(migration_ledger_xlsx(("stable.json", &stable)).unwrap()).unwrap();
        let previous_error = refresh_migration_ledger_xlsx(&stable_book.presentation, ("after.json", &after))
            .expect_err("a previously identified ledger cannot guess missing current references");
        assert!(previous_error.contains("bom-ref"), "{previous_error}");
        assert!(before_sheet.cell(1, 0).is_none_or(|c| c.text.is_empty()));
        assert_eq!(before_sheet.cell(1, 17).unwrap().text, "Missing bom-ref");

        // Legacy workbooks could show an invented index as if it were a declared reference.
        // Never attach its previous review notes to a real asset with that same name.
        let mut legacy_row: Row = (0..LEDGER_COLUMNS.len() as u32 - 1)
            .map(|col| before_sheet.cell(1, col).map_or(String::new(), |c| c.text.clone()))
            .collect();
        legacy_row[0] = "unreferenced-1".into();
        legacy_row[11] = "Legacy owner".into();
        let legacy_columns = &LEDGER_COLUMNS[..LEDGER_COLUMNS.len() - 1];
        let legacy = write_workbook([(LEDGER_SHEET, legacy_columns, vec![legacy_row.clone()])]).unwrap();
        let legacy = crate::open(legacy).unwrap();
        let explicitly_named = snapshot(&[("Signing", Some("unreferenced-1"))]);
        let error = refresh_migration_ledger_xlsx(&legacy.presentation, ("named.json", &explicitly_named))
            .expect_err("ambiguous legacy reference");
        assert!(error.contains("bom-ref"), "{error}");

        // A documented explicit reference in a new workbook isn't ambiguous.
        let named = crate::open(migration_ledger_xlsx(("named.json", &explicitly_named)).unwrap()).unwrap();
        let named_new = refresh_migration_ledger_xlsx(&named.presentation, ("named.json", &explicitly_named)).unwrap();
        let named_new = crate::open(named_new).unwrap();
        assert_eq!(sheet_by_name(&named_new.presentation, LEDGER_SHEET).cell(1, 0).unwrap().text, "unreferenced-1");

        // Legacy non-positional declared references continue to carry review columns.
        legacy_row[0] = "sign".into();
        let legacy = write_workbook([(LEDGER_SHEET, legacy_columns, vec![legacy_row])]).unwrap();
        let legacy = crate::open(legacy).unwrap();
        let reversed = snapshot(&[("Transport", Some("transport")), ("Signing", Some("sign"))]);
        let refreshed = refresh_migration_ledger_xlsx(&legacy.presentation, ("reversed.json", &reversed)).unwrap();
        let refreshed = crate::open(refreshed).unwrap();
        let result = sheet_by_name(&refreshed.presentation, LEDGER_SHEET);
        assert_eq!(result.cell(1, 0).unwrap().text, "transport");
        assert!(result.cell(1, 11).is_none_or(|c| c.text.is_empty()));
        assert_eq!(result.cell(2, 0).unwrap().text, "sign");
        assert_eq!(result.cell(2, 11).unwrap().text, "Legacy owner");
    }

    #[test]
    fn flags_immediate_weak_and_high_hndl_assets() {
        let cbom = br#"{
          "bomFormat": "CycloneDX",
          "specVersion": "1.6",
          "components": [
            {
              "type": "cryptographic-asset",
              "bom-ref": "sha1",
              "name": "SHA-1",
              "cryptoProperties": {
                "assetType": "algorithm",
                "oid": "1.3.14.3.2.26",
                "algorithmProperties": { "primitive": "hash" }
              }
            },
            {
              "type": "cryptographic-asset",
              "bom-ref": "x25519",
              "name": "X25519",
              "cryptoProperties": {
                "assetType": "algorithm",
                "oid": "1.3.101.110",
                "algorithmProperties": { "primitive": "key-agree" }
              }
            },
            {
              "type": "cryptographic-asset",
              "bom-ref": "hybrid-kem",
              "name": "X25519MLKEM768",
              "cryptoProperties": {
                "assetType": "algorithm",
                "algorithmProperties": { "primitive": "kem", "nistQuantumSecurityLevel": 3 }
              }
            }
          ]
        }"#;
        let bytes = migration_ledger_xlsx(("test.cdx.json", cbom)).unwrap();
        let opened = crate::open(bytes).unwrap();
        let sheet = sheet_by_name(&opened.presentation, LEDGER_SHEET);

        assert_eq!(sheet.cell(1, 0).unwrap().text, "sha1");
        assert_eq!(sheet.cell(1, 6).unwrap().text, "Immediate");
        assert_eq!(sheet.cell(1, 7).unwrap().text, "Medium");

        assert_eq!(sheet.cell(2, 0).unwrap().text, "x25519");
        assert_eq!(sheet.cell(2, 6).unwrap().text, "Deprecate by 2030");
        assert_eq!(sheet.cell(2, 7).unwrap().text, "High");

        assert_eq!(sheet.cell(3, 0).unwrap().text, "hybrid-kem");
        assert_eq!(sheet.cell(3, 6).unwrap().text, "Transition / Hybrid");
        assert_eq!(sheet.cell(3, 7).unwrap().text, "Low");
    }
}
