// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! SARIF v2.1.0 review ledger (with cross-scan human annotation carry-over),
//! OpenVEX v0.2.0 export from reviewed SBOM/OSV workbooks, and SPDX 2.3 JSON
//! component normalization.

use std::collections::{BTreeMap, BTreeSet};

use ibis_doc_model::{CellValue, Presentation, sheet::Sheet, sheet_calc::sheet_of_slide};
use serde_json::{Value, json};

use super::{Inventory, Package, component_identity, package, write_workbook};

pub const SARIF_HEADERS: &[&str] = &[
    "Tool",
    "Rule ID",
    "Level",
    "Location",
    "Line",
    "Message",
    "Fingerprint",
    "Owner",
    "Due date",
    "Decision",
    "Rationale",
    "Evidence",
    "Review flag",
];

const TRACKING: [&str; 6] = [
    "Owner",
    "Due date",
    "Decision",
    "Rationale",
    "Evidence",
    "Review flag",
];

#[derive(Debug, Clone)]
pub struct SarifFinding {
    pub tool: String,
    pub rule_id: String,
    pub level: String,
    pub location: String,
    pub line: String,
    pub message: String,
    pub fingerprint: String,
}

#[derive(Debug, Clone)]
pub struct SarifRunSummary {
    pub tool: String,
    pub version: String,
    pub results: usize,
}

/// Parse a SARIF v2.1.0 JSON document into normalized findings and run summaries.
pub fn parse_sarif(doc: &Value) -> Result<(Vec<SarifFinding>, Vec<SarifRunSummary>), String> {
    let version = doc["version"].as_str().unwrap_or("");
    if version != "2.1.0" {
        return Err(format!("expected SARIF version 2.1.0, got {version:?}"));
    }
    let runs = doc["runs"]
        .as_array()
        .ok_or("expected SARIF runs array")?;

    let mut findings = Vec::new();
    let mut summaries = Vec::new();

    for run in runs {
        let driver = &run["tool"]["driver"];
        let tool = driver["name"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or("unknown-tool")
            .to_string();
        let tool_version = driver["semanticVersion"]
            .as_str()
            .or_else(|| driver["version"].as_str())
            .unwrap_or("—")
            .to_string();

        let results = run["results"].as_array().map(Vec::as_slice).unwrap_or(&[]);
        summaries.push(SarifRunSummary {
            tool: tool.clone(),
            version: tool_version,
            results: results.len(),
        });

        for res in results {
            let rule_id = res["ruleId"]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or("unspecified-rule")
                .to_string();
            let level = res["level"].as_str().unwrap_or("warning").to_string();
            let message = res["message"]["text"]
                .as_str()
                .unwrap_or("")
                .trim()
                .to_string();

            let phys = res["locations"]
                .as_array()
                .and_then(|locs| locs.first())
                .map(|loc| &loc["physicalLocation"]);
            let location = phys
                .and_then(|p| p["artifactLocation"]["uri"].as_str())
                .unwrap_or("—")
                .to_string();
            let line = phys
                .and_then(|p| p["region"]["startLine"].as_u64())
                .map(|n| n.to_string())
                .unwrap_or_else(|| "—".to_string());

            let fingerprint = res["partialFingerprints"]
                .as_object()
                .and_then(|obj| obj.values().find_map(|v| v.as_str()))
                .or_else(|| {
                    res["fingerprints"]
                        .as_object()
                        .and_then(|obj| obj.values().find_map(|v| v.as_str()))
                })
                .map(str::to_owned)
                .unwrap_or_else(|| format!("{location}:{line}"));

            findings.push(SarifFinding {
                tool: tool.clone(),
                rule_id,
                level,
                location,
                line,
                message,
                fingerprint,
            });
        }
    }

    Ok((findings, summaries))
}

fn sarif_findings_sheet(book: &Presentation) -> Option<&Sheet> {
    let sheet = book
        .workbook
        .as_ref()?
        .sheets
        .iter()
        .find(|s| s.name == "Findings")?;
    let id = sheet.slide?;
    book.slides
        .iter()
        .find(|s| s.id == id)
        .and_then(sheet_of_slide)
        .map(AsRef::as_ref)
}

fn col_index(sheet: &Sheet, name: &str) -> Option<u32> {
    sheet
        .cells_in_rows(0, 0)
        .iter()
        .find(|c| c.text == name)
        .map(|c| c.column)
}

/// Export a SARIF v2.1.0 scan as a reviewable XLSX ledger.
pub fn sarif_review_xlsx(input: (&str, &[u8])) -> Result<Vec<u8>, String> {
    let doc: Value =
        serde_json::from_slice(input.1).map_err(|e| format!("{}: {e}", input.0))?;
    let (findings, summaries) = parse_sarif(&doc)?;

    let mut rows = Vec::with_capacity(findings.len());
    for f in findings {
        rows.push(vec![
            f.tool,
            f.rule_id,
            f.level,
            f.location,
            f.line,
            f.message,
            f.fingerprint,
            String::new(),
            String::new(),
            String::new(),
            String::new(),
            String::new(),
            "New finding".to_string(),
        ]);
    }
    let run_rows: Vec<Vec<String>> = summaries
        .into_iter()
        .map(|s| vec![s.tool, s.version, s.results.to_string()])
        .collect();

    write_workbook([
        ("Findings", SARIF_HEADERS, rows),
        ("Runs", &["Tool", "Version", "Results"], run_rows),
        (
            "Notes",
            &["Source", "Scope"],
            vec![vec![
                input.0.to_string(),
                "SARIF v2.1.0 review ledger. Identity key: (Tool, Rule ID, Fingerprint)."
                    .to_string(),
            ]],
        ),
    ])
}

/// Refresh an existing SARIF review XLSX workbook with a newer SARIF scan,
/// preserving Owner, Due date, Decision, Rationale, and Evidence.
pub fn refresh_sarif_review_xlsx(
    book: &Presentation,
    input: (&str, &[u8]),
) -> Result<Vec<u8>, String> {
    let sheet = sarif_findings_sheet(book).ok_or("Expected a SARIF Findings sheet")?;
    let tool_col = col_index(sheet, "Tool").ok_or("Missing Tool column")?;
    let rule_col = col_index(sheet, "Rule ID").ok_or("Missing Rule ID column")?;
    let fp_col = col_index(sheet, "Fingerprint").ok_or("Missing Fingerprint column")?;
    let track_cols = TRACKING.map(|name| col_index(sheet, name));

    let mut prev: BTreeMap<(String, String, String), ([String; 6], Vec<String>)> = BTreeMap::new();
    let row_indices: BTreeSet<u32> = sheet
        .cells
        .iter()
        .filter_map(|c| (c.row > 0).then_some(c.row))
        .collect();
    for r in row_indices {
        let cell_str = |c: u32| -> String {
            sheet
                .cell(r, c)
                .map_or(String::new(), |cell| match &cell.value {
                    CellValue::Text(s) if cell.formula.is_none() => s.clone(),
                    _ => cell.text.clone(),
                })
        };
        let key = (cell_str(tool_col), cell_str(rule_col), cell_str(fp_col));
        if key.0.is_empty() && key.1.is_empty() {
            continue;
        }
        let tracking = track_cols.map(|mc| mc.map(cell_str).unwrap_or_default());
        let level = col_index(sheet, "Level").map(cell_str).unwrap_or_default();
        let loc = col_index(sheet, "Location").map(cell_str).unwrap_or_default();
        let line = col_index(sheet, "Line").map(cell_str).unwrap_or_default();
        let msg = col_index(sheet, "Message").map(cell_str).unwrap_or_default();
        prev.insert(key, (tracking, vec![level, loc, line, msg]));
    }

    let doc: Value =
        serde_json::from_slice(input.1).map_err(|e| format!("{}: {e}", input.0))?;
    let (findings, summaries) = parse_sarif(&doc)?;

    let mut rows = Vec::new();
    for f in findings {
        let key = (f.tool.clone(), f.rule_id.clone(), f.fingerprint.clone());
        let mut tracking = match prev.remove(&key) {
            Some((mut old_t, _)) => {
                if old_t[5].starts_with("Not reported") {
                    old_t[5] = "Re-detected · review required".to_string();
                } else if old_t[2].is_empty() {
                    old_t[5] = "Open · needs triage".to_string();
                } else {
                    old_t[5] = "Still reported · decision retained".to_string();
                }
                old_t
            }
            None => [
                String::new(),
                String::new(),
                String::new(),
                String::new(),
                String::new(),
                "New finding".to_string(),
            ],
        };
        if tracking[5].is_empty() {
            tracking[5] = "Reviewed".to_string();
        }
        rows.push(vec![
            f.tool,
            f.rule_id,
            f.level,
            f.location,
            f.line,
            f.message,
            f.fingerprint,
            tracking[0].clone(),
            tracking[1].clone(),
            tracking[2].clone(),
            tracking[3].clone(),
            tracking[4].clone(),
            tracking[5].clone(),
        ]);
    }

    for ((tool, rule_id, fp), (mut tracking, meta)) in prev {
        tracking[5] = "Not reported in latest SARIF".to_string();
        rows.push(vec![
            tool,
            rule_id,
            meta.first().cloned().unwrap_or_default(),
            meta.get(1).cloned().unwrap_or_default(),
            meta.get(2).cloned().unwrap_or_default(),
            meta.get(3).cloned().unwrap_or_default(),
            fp,
            tracking[0].clone(),
            tracking[1].clone(),
            tracking[2].clone(),
            tracking[3].clone(),
            tracking[4].clone(),
            tracking[5].clone(),
        ]);
    }

    let run_rows: Vec<Vec<String>> = summaries
        .into_iter()
        .map(|s| vec![s.tool, s.version, s.results.to_string()])
        .collect();

    write_workbook([
        ("Findings", SARIF_HEADERS, rows),
        ("Runs", &["Tool", "Version", "Results"], run_rows),
        (
            "Notes",
            &["Source", "Scope"],
            vec![vec![
                input.0.to_string(),
                "Refreshed SARIF v2.1.0 review ledger.".to_string(),
            ]],
        ),
    ])
}

fn map_decision_to_openvex_status(decision: &str) -> &'static str {
    let d = decision.trim().to_ascii_lowercase();
    if d.contains("not_affected")
        || d.contains("not affected")
        || d.contains("false positive")
        || d.contains("unaffected")
        || d.contains("影響なし")
        || d.contains("誤検知")
    {
        "not_affected"
    } else if d.contains("fixed")
        || d.contains("remediated")
        || d.contains("patched")
        || d.contains("対策済")
        || d.contains("修正済")
    {
        "fixed"
    } else if d.contains("affected")
        || d.contains("open")
        || d.contains("deferred")
        || d.contains("mitigate")
        || d.contains("要対応")
        || d.contains("影響あり")
    {
        "affected"
    } else {
        "under_investigation"
    }
}

fn ecosystem_to_purl_type(ecosystem: &str) -> Option<&'static str> {
    match ecosystem.trim() {
        "crates.io" | "cargo" => Some("cargo"),
        "npm" => Some("npm"),
        "PyPI" | "pypi" => Some("pypi"),
        "Go" | "golang" => Some("golang"),
        "Maven" | "maven" => Some("maven"),
        "NuGet" | "nuget" => Some("nuget"),
        _ => None,
    }
}

/// Export an OpenVEX v0.2.0 JSON document from a reviewed `sbom_review` XLSX workbook.
pub fn export_openvex_from_workbook(
    book: &Presentation,
    author: &str,
    timestamp: &str,
) -> Result<String, String> {
    let sheet = sarif_findings_sheet(book).ok_or("Expected a Findings sheet")?;
    let eco_col = col_index(sheet, "Ecosystem").ok_or("Missing Ecosystem column")?;
    let pkg_col = col_index(sheet, "Package").ok_or("Missing Package column")?;
    let osv_col = col_index(sheet, "OSV ID").ok_or("Missing OSV ID column")?;
    let ver_col = col_index(sheet, "Version").or_else(|| col_index(sheet, "New scan"));
    let dec_col = col_index(sheet, "Decision");
    let rat_col = col_index(sheet, "Rationale");

    let row_indices: BTreeSet<u32> = sheet
        .cells
        .iter()
        .filter_map(|c| (c.row > 0).then_some(c.row))
        .collect();

    let mut statements = Vec::new();
    for r in row_indices {
        let cell_str = |c: u32| -> String {
            sheet
                .cell(r, c)
                .map_or(String::new(), |cell| match &cell.value {
                    CellValue::Text(s) if cell.formula.is_none() => s.clone(),
                    _ => cell.text.clone(),
                })
        };
        let eco = cell_str(eco_col);
        let pkg = cell_str(pkg_col);
        let osv_id = cell_str(osv_col);
        if eco.is_empty() || pkg.is_empty() || osv_id.is_empty() {
            continue;
        }
        let ver = ver_col.map(cell_str).unwrap_or_default();
        let decision = dec_col.map(cell_str).unwrap_or_default();
        let rationale = rat_col.map(cell_str).unwrap_or_default();

        let status = map_decision_to_openvex_status(&decision);
        let purl = match ecosystem_to_purl_type(&eco) {
            Some(pt) if !ver.is_empty() && ver != "—" => format!("pkg:{pt}/{pkg}@{ver}"),
            Some(pt) => format!("pkg:{pt}/{pkg}"),
            None => format!("pkg:generic/{eco}/{pkg}"),
        };

        let mut stmt = json!({
            "vulnerability": { "name": osv_id },
            "products": [{
                "@id": purl,
                "identifiers": { "purl": purl }
            }],
            "status": status,
        });
        if !rationale.is_empty() {
            if status == "not_affected" {
                stmt["justification"] = json!("vulnerable_code_not_in_execute_path");
                stmt["impact_statement"] = json!(rationale);
            } else if status == "affected" {
                stmt["action_statement"] = json!(rationale);
            } else {
                stmt["status_notes"] = json!(rationale);
            }
        } else if status == "not_affected" {
            stmt["justification"] = json!("vulnerable_code_not_in_execute_path");
            stmt["impact_statement"] = json!("Marked not affected in soraneDocs review ledger.");
        }
        statements.push(stmt);
    }

    let doc = json!({
        "@context": "https://openvex.dev/ns/v0.2.0",
        "@id": "https://sorane.dev/vex/generated",
        "author": author,
        "timestamp": timestamp,
        "version": 1,
        "statements": statements
    });
    serde_json::to_string_pretty(&doc).map_err(|e| e.to_string())
}

/// Normalize an SPDX 2.3 or SPDX 3.0 JSON/JSON-LD document into the shared `sbom_review` Inventory map.
pub fn extract_spdx_inventory(doc: &Value) -> Result<Inventory, String> {
    let mut inv: Inventory = BTreeMap::new();

    // SPDX 3.0 JSON-LD (`@graph` or `element`)
    if let Some(elements) = doc["@graph"]
        .as_array()
        .or_else(|| doc["element"].as_array())
    {
        let mut found_spdx3 = false;
        for el in elements {
            let ty = el["type"]
                .as_str()
                .or_else(|| el["@type"].as_str())
                .unwrap_or("");
            if matches!(ty, "software_Package" | "Package" | "software:Package") {
                found_spdx3 = true;
                let mut matched_purl = false;
                if let Some(ext_ids) = el["externalIdentifier"].as_array() {
                    for ext in ext_ids {
                        if ext["externalIdentifierType"].as_str() == Some("purl")
                            && let Some(purl) = ext["identifier"].as_str()
                            && let Some((key, purl_ver)) = component_identity(purl)
                        {
                            let ver = el["software_packageVersion"]
                                .as_str()
                                .or_else(|| el["packageVersion"].as_str())
                                .or(purl_ver.as_deref());
                            let entry = inv.entry(key).or_default();
                            if let Some(v) = ver.filter(|s| !s.is_empty()) {
                                entry.insert(v.to_string());
                            }
                            matched_purl = true;
                        }
                    }
                }
                if !matched_purl
                    && let Some(name) = el["name"].as_str().filter(|s| !s.is_empty())
                {
                    let key: Package = package("SPDX-3.0".to_string(), name.to_string());
                    let entry = inv.entry(key).or_default();
                    if let Some(v) = el["software_packageVersion"]
                        .as_str()
                        .or_else(|| el["packageVersion"].as_str())
                        .filter(|s| !s.is_empty())
                    {
                        entry.insert(v.to_string());
                    }
                }
            }
        }
        if found_spdx3 {
            return Ok(inv);
        }
    }

    // SPDX 2.x JSON
    let spdx_ver = doc["spdxVersion"].as_str().unwrap_or("");
    if !spdx_ver.starts_with("SPDX-2.") {
        return Err(format!("expected SPDX-2.x or SPDX 3.0 document, got {spdx_ver:?}"));
    }
    let packages = doc["packages"]
        .as_array()
        .ok_or("expected SPDX packages array")?;
    for pkg in packages {
        let mut matched_purl = false;
        if let Some(refs) = pkg["externalRefs"].as_array() {
            for r in refs {
                if r["referenceType"].as_str() == Some("purl")
                    && let Some(purl) = r["referenceLocator"].as_str()
                    && let Some((key, purl_ver)) = component_identity(purl)
                {
                    let ver = pkg["versionInfo"].as_str().or(purl_ver.as_deref());
                    let entry = inv.entry(key).or_default();
                    if let Some(v) = ver.filter(|s| !s.is_empty()) {
                        entry.insert(v.to_string());
                    }
                    matched_purl = true;
                }
            }
        }
        if !matched_purl
            && let Some(name) = pkg["name"].as_str().filter(|s| !s.is_empty())
        {
            let key: Package = package("SPDX".to_string(), name.to_string());
            let entry = inv.entry(key).or_default();
            if let Some(v) = pkg["versionInfo"].as_str().filter(|s| !s.is_empty()) {
                entry.insert(v.to_string());
            }
        }
    }
    Ok(inv)
}

/// Render an OASIS CSAF 2.0 advisory JSON document as Markdown.
pub fn parse_csaf_to_markdown(doc: &Value) -> Result<String, String> {
    let csaf_ver = doc["document"]["csaf_version"].as_str().unwrap_or("");
    if csaf_ver != "2.0" {
        return Err(format!("expected CSAF 2.0 document, got {csaf_ver:?}"));
    }
    let title = doc["document"]["title"].as_str().unwrap_or("CSAF Advisory");
    let tracking_id = doc["document"]["tracking"]["id"].as_str().unwrap_or("—");
    let publisher = doc["document"]["publisher"]["name"]
        .as_str()
        .unwrap_or("—");
    let tlp = doc["document"]["distribution"]["tlp"]["label"]
        .as_str()
        .unwrap_or("—");

    let mut out = format!("# {title}\n\n");
    out.push_str(&format!(
        "- **Tracking ID**: `{tracking_id}`\n- **Publisher**: {publisher}\n- **TLP**: {tlp}\n\n"
    ));

    let vulns = doc["vulnerabilities"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    if !vulns.is_empty() {
        out.push_str("| CVE | CWE | Base Score | Severity | Summary |\n");
        out.push_str("| --- | --- | ---: | --- | --- |\n");
        for v in vulns {
            let cve = v["cve"].as_str().unwrap_or("—");
            let cwe = v["cwe"]["id"].as_str().unwrap_or("—");
            let cvss = v["scores"]
                .as_array()
                .and_then(|s| s.first())
                .map(|s| &s["cvss_v3"]);
            let score = cvss
                .and_then(|c| c["baseScore"].as_f64())
                .map(|n| format!("{n:.1}"))
                .unwrap_or_else(|| "—".to_string());
            let sev = cvss
                .and_then(|c| c["baseSeverity"].as_str())
                .unwrap_or("—");
            let summary = v["title"]
                .as_str()
                .or_else(|| {
                    v["notes"]
                        .as_array()
                        .and_then(|n| n.first())
                        .and_then(|n| n["text"].as_str())
                })
                .unwrap_or("—")
                .replace('|', "\\|");
            out.push_str(&format!("| {cve} | {cwe} | {score} | {sev} | {summary} |\n"));
        }
    }
    Ok(out)
}

/// Export an OASIS CSAF 2.0 advisory JSON document as an XLSX review workbook.
pub fn csaf_review_xlsx(input: (&str, &[u8])) -> Result<Vec<u8>, String> {
    let doc: Value =
        serde_json::from_slice(input.1).map_err(|e| format!("{}: {e}", input.0))?;
    let csaf_ver = doc["document"]["csaf_version"].as_str().unwrap_or("");
    if csaf_ver != "2.0" {
        return Err(format!("expected CSAF 2.0 document, got {csaf_ver:?}"));
    }
    let tracking_id = doc["document"]["tracking"]["id"].as_str().unwrap_or("—");
    let vulns = doc["vulnerabilities"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(&[]);

    let mut rows = Vec::with_capacity(vulns.len());
    for v in vulns {
        let cve = v["cve"].as_str().unwrap_or("—").to_string();
        let cwe = v["cwe"]["id"].as_str().unwrap_or("—").to_string();
        let cvss = v["scores"]
            .as_array()
            .and_then(|s| s.first())
            .map(|s| &s["cvss_v3"]);
        let score = cvss
            .and_then(|c| c["baseScore"].as_f64())
            .map(|n| format!("{n:.1}"))
            .unwrap_or_else(|| "—".to_string());
        let sev = cvss
            .and_then(|c| c["baseSeverity"].as_str())
            .unwrap_or("—")
            .to_string();
        let rem = v["remediations"]
            .as_array()
            .and_then(|r| r.first())
            .and_then(|r| r["details"].as_str())
            .unwrap_or("—")
            .to_string();
        rows.push(vec![
            tracking_id.to_string(),
            cve,
            cwe,
            score,
            sev,
            rem,
            String::new(),
            String::new(),
            String::new(),
        ]);
    }

    let headers: &[&str] = &[
        "Advisory ID",
        "CVE",
        "CWE",
        "Base Score",
        "Severity",
        "Remediation",
        "Owner",
        "Decision",
        "Notes",
    ];
    write_workbook([("CSAF Vulnerabilities", headers, rows)])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sarif_review_and_refresh_preserves_triage_decisions() {
        let sarif_v1 = json!({
            "version": "2.1.0",
            "runs": [{
                "tool": { "driver": { "name": "Semgrep", "semanticVersion": "1.90.0" } },
                "results": [
                    {
                        "ruleId": "rust.lang.security.unsafe-usage",
                        "level": "warning",
                        "message": { "text": "Avoid unsafe block" },
                        "locations": [{
                            "physicalLocation": {
                                "artifactLocation": { "uri": "src/lib.rs" },
                                "region": { "startLine": 42 }
                            }
                        }],
                        "partialFingerprints": { "primaryLocationLineHash": "abc123" }
                    },
                    {
                        "ruleId": "rust.lang.security.hardcoded-secret",
                        "level": "error",
                        "message": { "text": "Hardcoded token" },
                        "locations": [{
                            "physicalLocation": {
                                "artifactLocation": { "uri": "src/auth.rs" },
                                "region": { "startLine": 10 }
                            }
                        }],
                        "partialFingerprints": { "primaryLocationLineHash": "def456" }
                    }
                ]
            }]
        });
        let mut records: Vec<Vec<String>> = {
            let doc: Value = serde_json::from_str(&sarif_v1.to_string()).unwrap();
            let (findings, _) = parse_sarif(&doc).unwrap();
            findings
                .into_iter()
                .map(|f| {
                    vec![
                        f.tool,
                        f.rule_id,
                        f.level,
                        f.location,
                        f.line,
                        f.message,
                        f.fingerprint,
                        String::new(),
                        String::new(),
                        String::new(),
                        String::new(),
                        String::new(),
                        "New finding".to_string(),
                    ]
                })
                .collect()
        };
        records[0][7] = "Bob".to_string();
        records[0][9] = "not_affected".to_string();
        records[0][10] = "Wrapped behind safe invariant".to_string();
        let xlsx1 = write_workbook([("Findings", SARIF_HEADERS, records)]).unwrap();
        let opened = crate::open(xlsx1).unwrap();

        // Second scan: first finding still present, second fixed/removed
        let sarif_v2 = json!({
            "version": "2.1.0",
            "runs": [{
                "tool": { "driver": { "name": "Semgrep", "semanticVersion": "1.91.0" } },
                "results": [
                    {
                        "ruleId": "rust.lang.security.unsafe-usage",
                        "level": "warning",
                        "message": { "text": "Avoid unsafe block" },
                        "locations": [{
                            "physicalLocation": {
                                "artifactLocation": { "uri": "src/lib.rs" },
                                "region": { "startLine": 45 }
                            }
                        }],
                        "partialFingerprints": { "primaryLocationLineHash": "abc123" }
                    }
                ]
            }]
        });
        let xlsx2 = refresh_sarif_review_xlsx(
            &opened.presentation,
            ("scan2.sarif", sarif_v2.to_string().as_bytes()),
        )
        .unwrap();
        let opened2 = crate::open(xlsx2).unwrap();
        let sheet2 = sarif_findings_sheet(&opened2.presentation).unwrap();
        assert_eq!(sheet2.cell(1, 7).unwrap().text, "Bob");
        assert_eq!(sheet2.cell(1, 9).unwrap().text, "not_affected");
        assert_eq!(sheet2.cell(2, 12).unwrap().text, "Not reported in latest SARIF");
    }

    #[test]
    fn exports_openvex_from_reviewed_sbom_workbook_and_parses_spdx() {
        let headers: &[&str] = &[
            "Ecosystem",
            "Package",
            "Version",
            "OSV ID",
            "Fixed versions",
            "Advisory URL",
            "Owner",
            "Due date",
            "Decision",
            "Rationale",
            "Evidence",
            "Review flag",
        ];
        let xlsx = write_workbook([(
            "Findings",
            headers,
            vec![vec![
                "crates.io".into(),
                "openssl".into(),
                "3.0.1".into(),
                "RUSTSEC-2026-0001".into(),
                "—".into(),
                "https://rustsec.org/advisories/RUSTSEC-2026-0001".into(),
                "Alice".into(),
                "2026-12-31".into(),
                "not_affected".into(),
                "Affected cipher suite disabled".into(),
                "PR #42".into(),
                "Reviewed".into(),
            ]],
        )])
        .unwrap();
        let opened = crate::open(xlsx).unwrap();
        let vex_json =
            export_openvex_from_workbook(&opened.presentation, "sec@sorane.dev", "2026-12-10T00:00:00Z")
                .unwrap();
        let vex: Value = serde_json::from_str(&vex_json).unwrap();
        assert_eq!(vex["@context"], "https://openvex.dev/ns/v0.2.0");
        assert_eq!(vex["statements"][0]["status"], "not_affected");
        assert_eq!(
            vex["statements"][0]["vulnerability"]["name"],
            "RUSTSEC-2026-0001"
        );

        let spdx = json!({
            "spdxVersion": "SPDX-2.3",
            "packages": [{
                "name": "serde",
                "versionInfo": "1.0.210",
                "externalRefs": [{
                    "referenceType": "purl",
                    "referenceLocator": "pkg:cargo/serde@1.0.210"
                }]
            }]
        });
        let inv = extract_spdx_inventory(&spdx).unwrap();
        assert!(inv.contains_key(&("crates.io".to_string(), "serde".to_string())));
    }

    #[test]
    fn spdx3_and_csaf2_are_parsed_and_exported() {
        let spdx3 = json!({
            "@context": "https://spdx.org/rdf/3.0.1/spdx-context.jsonld",
            "@graph": [{
                "type": "software_Package",
                "name": "tokio",
                "software_packageVersion": "1.42.0",
                "externalIdentifier": [{
                    "externalIdentifierType": "purl",
                    "identifier": "pkg:cargo/tokio@1.42.0"
                }]
            }]
        });
        let inv3 = extract_spdx_inventory(&spdx3).unwrap();
        assert!(inv3.contains_key(&("crates.io".to_string(), "tokio".to_string())));

        let csaf = json!({
            "document": {
                "csaf_version": "2.0",
                "title": "Sample Security Advisory",
                "tracking": { "id": "SORANE-SA-2026-001" },
                "publisher": { "name": "Sorane PSIRT" },
                "distribution": { "tlp": { "label": "GREEN" } }
            },
            "vulnerabilities": [{
                "cve": "CVE-2026-1234",
                "cwe": { "id": "CWE-79" },
                "title": "Reflected XSS",
                "scores": [{ "cvss_v3": { "baseScore": 6.1, "baseSeverity": "MEDIUM" } }],
                "remediations": [{ "details": "Upgrade to 2.0.1" }]
            }]
        });
        let md = parse_csaf_to_markdown(&csaf).unwrap();
        assert!(md.contains("SORANE-SA-2026-001"));
        assert!(md.contains("CVE-2026-1234"));
        assert!(md.contains("6.1"));

        let xlsx = csaf_review_xlsx(("advisory.csaf.json", csaf.to_string().as_bytes())).unwrap();
        let opened = crate::open(xlsx).unwrap();
        assert_eq!(
            opened.presentation.workbook.as_ref().unwrap().sheets[0].name,
            "CSAF Vulnerabilities"
        );
    }
}
