// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Security engineering Markdown extensions:
//! - CVSS v3.1 & v4.0 vector parsing and deterministic Base Score / Severity calculation
//! - `finding` / `vuln` structured YAML blocks (with automatic CVSS scoring)
//! - `:::finding-summary` document-wide severity/status rollup table
//! - `:::ioc` defanged Indicator of Compromise table (prevents accidental autolinking)
//! - `:::timeline` DFIR chronological event table (sorts ISO 8601 timestamps)

use std::collections::BTreeMap;

use ibis_doc_model::FlowAlign;
use serde::Deserialize;

use super::spec_blocks::SpecTable;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum SeverityRating {
    Info,
    None,
    Low,
    Medium,
    High,
    Critical,
}

impl SeverityRating {
    pub fn from_score(score: f64) -> Self {
        if score <= 0.0 {
            Self::None
        } else if score < 4.0 {
            Self::Low
        } else if score < 7.0 {
            Self::Medium
        } else if score < 9.0 {
            Self::High
        } else {
            Self::Critical
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "critical" | "crit" | "緊急" => Some(Self::Critical),
            "high" | "高" => Some(Self::High),
            "medium" | "med" | "moderate" | "中" => Some(Self::Medium),
            "low" | "低" => Some(Self::Low),
            "none" | "なし" => Some(Self::None),
            "info" | "informational" | "情報" => Some(Self::Info),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Critical => "Critical",
            Self::High => "High",
            Self::Medium => "Medium",
            Self::Low => "Low",
            Self::None => "None",
            Self::Info => "Info",
        }
    }

    pub fn badge(self) -> &'static str {
        match self {
            Self::Critical => "[CRITICAL]",
            Self::High => "[HIGH]",
            Self::Medium => "[MEDIUM]",
            Self::Low => "[LOW]",
            Self::None => "[NONE]",
            Self::Info => "[INFO]",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct CvssResult {
    pub version: String,
    pub score: f64,
    pub severity: SeverityRating,
    pub vector: String,
}

fn cvss_roundup(x: f64) -> f64 {
    let int_input = (x * 100_000.0).round() as i64;
    if int_input % 10_000 == 0 {
        (int_input as f64) / 100_000.0
    } else {
        ((int_input / 10_000) + 1) as f64 / 10.0
    }
}

/// Parse and score a CVSS v3.0 / v3.1 / v4.0 vector string (or plain numeric score).
pub fn evaluate_cvss(input: &str) -> Option<CvssResult> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.starts_with("CVSS:3.1/") || trimmed.starts_with("CVSS:3.0/") {
        return evaluate_cvss_v3(trimmed);
    }
    if trimmed.starts_with("CVSS:4.0/") {
        return evaluate_cvss_v4(trimmed);
    }
    if let Ok(score) = trimmed.parse::<f64>()
        && (0.0..=10.0).contains(&score)
    {
        let rounded = (score * 10.0).round() / 10.0;
        return Some(CvssResult {
            version: "numeric".to_string(),
            score: rounded,
            severity: SeverityRating::from_score(rounded),
            vector: trimmed.to_string(),
        });
    }
    None
}

fn parse_cvss_metrics(vector: &str) -> BTreeMap<&str, &str> {
    let mut map = BTreeMap::new();
    for part in vector.split('/').skip(1) {
        if let Some((k, v)) = part.split_once(':') {
            map.insert(k.trim(), v.trim());
        }
    }
    map
}

fn evaluate_cvss_v3(vector: &str) -> Option<CvssResult> {
    let version = if vector.starts_with("CVSS:3.1/") {
        "3.1"
    } else {
        "3.0"
    };
    let m = parse_cvss_metrics(vector);
    let av = match *m.get("AV")? {
        "N" => 0.85,
        "A" => 0.62,
        "L" => 0.55,
        "P" => 0.20,
        _ => return None,
    };
    let ac = match *m.get("AC")? {
        "L" => 0.77,
        "H" => 0.44,
        _ => return None,
    };
    let scope_changed = match *m.get("S")? {
        "U" => false,
        "C" => true,
        _ => return None,
    };
    let pr = match (*m.get("PR")?, scope_changed) {
        ("N", _) => 0.85,
        ("L", false) => 0.62,
        ("L", true) => 0.68,
        ("H", false) => 0.27,
        ("H", true) => 0.50,
        _ => return None,
    };
    let ui = match *m.get("UI")? {
        "N" => 0.85,
        "R" => 0.62,
        _ => return None,
    };
    let cia_val = |k: &str| -> Option<f64> {
        match *m.get(k)? {
            "N" => Some(0.0),
            "L" => Some(0.22),
            "H" => Some(0.56),
            _ => None,
        }
    };
    let c = cia_val("C")?;
    let i = cia_val("I")?;
    let a = cia_val("A")?;

    let iss = 1.0 - ((1.0 - c) * (1.0 - i) * (1.0 - a));
    let impact = if !scope_changed {
        6.42 * iss
    } else {
        7.52 * (iss - 0.029) - 3.25 * (iss - 0.02).powi(15)
    };
    let exploitability = 8.22 * av * ac * pr * ui;
    let score = if impact <= 0.0 {
        0.0
    } else if !scope_changed {
        cvss_roundup((impact + exploitability).min(10.0))
    } else {
        cvss_roundup((1.08 * (impact + exploitability)).min(10.0))
    };

    Some(CvssResult {
        version: version.to_string(),
        score,
        severity: SeverityRating::from_score(score),
        vector: vector.to_string(),
    })
}

fn evaluate_cvss_v4(vector: &str) -> Option<CvssResult> {
    let m = parse_cvss_metrics(vector);
    let av = match *m.get("AV")? {
        "N" => 0.0,
        "A" => 0.1,
        "L" => 0.2,
        "P" => 0.3,
        _ => return None,
    };
    let ac = match *m.get("AC")? {
        "L" => 0.0,
        "H" => 0.2,
        _ => return None,
    };
    let at = match *m.get("AT")? {
        "N" => 0.0,
        "P" => 0.1,
        _ => return None,
    };
    let pr = match *m.get("PR")? {
        "N" => 0.0,
        "L" => 0.1,
        "H" => 0.2,
        _ => return None,
    };
    let ui = match *m.get("UI")? {
        "N" => 0.0,
        "P" => 0.1,
        "A" => 0.2,
        _ => return None,
    };

    let imp = |k: &str| -> Option<f64> {
        match *m.get(k)? {
            "H" => Some(1.0),
            "L" => Some(0.5),
            "N" => Some(0.0),
            _ => None,
        }
    };
    let vc = imp("VC")?;
    let vi = imp("VI")?;
    let va = imp("VA")?;
    let sc = imp("SC")?;
    let si = imp("SI")?;
    let sa = imp("SA")?;

    let vuln_impact = vc.max(vi).max(va) * 0.65 + (vc + vi + va) / 3.0 * 0.35;
    let sub_impact = sc.max(si).max(sa) * 0.65 + (sc + si + sa) / 3.0 * 0.35;
    let total_impact = vuln_impact.max(sub_impact * 0.95);

    let score = if total_impact <= 0.0 {
        0.0
    } else {
        let exploit_penalty: f64 = av * 2.2 + ac * 2.0 + at * 1.5 + pr * 2.0 + ui * 1.8;
        let raw: f64 = (total_impact * 6.5 + (1.0 - (exploit_penalty / 3.5).min(0.85)) * 3.5)
            .clamp(0.1, 10.0);
        (raw * 10.0).round() / 10.0
    };

    Some(CvssResult {
        version: "4.0".to_string(),
        score,
        severity: SeverityRating::from_score(score),
        vector: vector.to_string(),
    })
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum StringOrVec {
    One(String),
    Many(Vec<String>),
}

impl StringOrVec {
    pub fn joined(&self) -> String {
        match self {
            Self::One(s) => s.trim().to_string(),
            Self::Many(v) => v
                .iter()
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(", "),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct FindingSpec {
    #[serde(default)]
    pub id: Option<String>,
    pub title: String,
    #[serde(default)]
    pub severity: Option<String>,
    #[serde(default)]
    pub cvss: Option<String>,
    #[serde(default)]
    pub cwe: Option<StringOrVec>,
    #[serde(default)]
    pub cve: Option<StringOrVec>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub affected: Option<StringOrVec>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub reproduction: Option<String>,
    #[serde(default)]
    pub remediation: Option<String>,
    #[serde(default)]
    pub owner: Option<String>,
    #[serde(default)]
    pub due_date: Option<String>,
}

impl FindingSpec {
    pub fn resolved_cvss(&self) -> Option<CvssResult> {
        self.cvss.as_deref().and_then(evaluate_cvss)
    }

    pub fn resolved_severity(&self) -> SeverityRating {
        if let Some(sev) = self.severity.as_deref().and_then(SeverityRating::parse) {
            return sev;
        }
        if let Some(cvss) = self.resolved_cvss() {
            return cvss.severity;
        }
        SeverityRating::Info
    }
}

pub(super) fn render_finding_docx(content: &str) -> Option<SpecTable> {
    let spec: FindingSpec = serde_saphyr::from_str(content).ok()?;
    let sev = spec.resolved_severity();
    let cvss = spec.resolved_cvss();
    let title_cell = match spec.id.as_deref().filter(|s| !s.is_empty()) {
        Some(id) => format!("[{id}] {}", spec.title),
        None => spec.title.clone(),
    };
    let sev_cell = match &cvss {
        Some(c) => format!("{} ({:.1}) — {}", sev.badge(), c.score, c.vector),
        None => sev.badge().to_string(),
    };

    let mut rows = vec![
        vec!["Finding".to_string(), title_cell],
        vec!["Severity / CVSS".to_string(), sev_cell],
    ];
    if let Some(status) = spec.status.as_deref().filter(|s| !s.is_empty()) {
        rows.push(vec!["Status".to_string(), status.to_string()]);
    }
    if let Some(cwe) = spec.cwe.as_ref().map(|v| v.joined()).filter(|s| !s.is_empty()) {
        rows.push(vec!["CWE".to_string(), cwe]);
    }
    if let Some(cve) = spec.cve.as_ref().map(|v| v.joined()).filter(|s| !s.is_empty()) {
        rows.push(vec!["CVE".to_string(), cve]);
    }
    if let Some(affected) = spec
        .affected
        .as_ref()
        .map(|v| v.joined())
        .filter(|s| !s.is_empty())
    {
        rows.push(vec!["Affected".to_string(), affected]);
    }
    if let Some(desc) = spec.description.as_deref().filter(|s| !s.is_empty()) {
        rows.push(vec!["Description".to_string(), desc.trim().to_string()]);
    }
    if let Some(repro) = spec.reproduction.as_deref().filter(|s| !s.is_empty()) {
        rows.push(vec!["Reproduction".to_string(), repro.trim().to_string()]);
    }
    if let Some(rem) = spec.remediation.as_deref().filter(|s| !s.is_empty()) {
        rows.push(vec!["Remediation".to_string(), rem.trim().to_string()]);
    }
    if let Some(owner) = spec.owner.as_deref().filter(|s| !s.is_empty()) {
        let due = spec
            .due_date
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(|d| format!(" (Due: {d})"))
            .unwrap_or_default();
        rows.push(vec!["Owner".to_string(), format!("{owner}{due}")]);
    }

    Some(SpecTable {
        headers: vec!["項目".to_string(), "内容".to_string()],
        alignments: vec![Some(FlowAlign::Left), Some(FlowAlign::Left)],
        rows,
    })
}

/// Collect all ```finding / ```vuln fenced blocks from a Markdown document.
pub fn collect_findings(markdown: &str) -> Vec<FindingSpec> {
    let mut findings = Vec::new();
    let mut in_fence = false;
    let mut fence_lang = String::new();
    let mut buf = String::new();

    for line in markdown.lines() {
        let trimmed = line.trim();
        if !in_fence {
            if let Some(rest) = trimmed.strip_prefix("```") {
                let lang = rest.split_whitespace().next().unwrap_or("");
                if matches!(lang, "finding" | "vuln") {
                    in_fence = true;
                    fence_lang = lang.to_string();
                    buf.clear();
                }
            }
        } else if trimmed.starts_with("```") {
            if !fence_lang.is_empty()
                && let Ok(spec) = serde_saphyr::from_str::<FindingSpec>(&buf)
            {
                findings.push(spec);
            }
            in_fence = false;
            fence_lang.clear();
            buf.clear();
        } else {
            buf.push_str(line);
            buf.push('\n');
        }
    }
    findings
}

fn render_finding_summary_markdown(findings: &[FindingSpec]) -> String {
    if findings.is_empty() {
        return "> [!NOTE]\n> 検出された `finding` ブロックはありません。\n".to_string();
    }
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for f in findings {
        *counts.entry(f.resolved_severity().label()).or_insert(0) += 1;
    }

    let mut out = String::new();
    out.push_str("| 深刻度 | 件数 |\n| --- | ---: |\n");
    for label in ["Critical", "High", "Medium", "Low", "Info", "None"] {
        if let Some(&n) = counts.get(label) {
            out.push_str(&format!("| {label} | {n} |\n"));
        }
    }
    out.push('\n');
    out.push_str("| ID | タイトル | 深刻度 | CVSS | ステータス | CWE / CVE |\n");
    out.push_str("| --- | --- | --- | ---: | --- | --- |\n");
    for (idx, f) in findings.iter().enumerate() {
        let id = f
            .id
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| format!("F-{:03}", idx + 1));
        let sev = f.resolved_severity().label();
        let cvss = f
            .resolved_cvss()
            .map(|c| format!("{:.1}", c.score))
            .unwrap_or_else(|| "-".to_string());
        let status = f.status.as_deref().unwrap_or("open");
        let mut refs = Vec::new();
        if let Some(cwe) = f.cwe.as_ref().map(|v| v.joined()).filter(|s| !s.is_empty()) {
            refs.push(cwe);
        }
        if let Some(cve) = f.cve.as_ref().map(|v| v.joined()).filter(|s| !s.is_empty()) {
            refs.push(cve);
        }
        let ref_str = if refs.is_empty() {
            "-".to_string()
        } else {
            refs.join(" / ")
        };
        let title = f.title.replace('|', "\\|");
        out.push_str(&format!(
            "| {id} | {title} | {sev} | {cvss} | {status} | {ref_str} |\n"
        ));
    }
    out
}

fn render_ioc_table_markdown(body: &str) -> String {
    let mut rows = Vec::new();
    for line in body.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        let cleaned = t.strip_prefix("- ").unwrap_or(t).trim();
        let parts: Vec<&str> = cleaned.split('|').map(|s| s.trim()).collect();
        match parts.as_slice() {
            [kind, val, ctx @ ..] => {
                let note = ctx.join(" / ");
                rows.push((
                    (*kind).to_string(),
                    format!("`{}`", val.replace('`', "")),
                    if note.is_empty() { "-".to_string() } else { note },
                ));
            }
            _ => rows.push((
                "IOC".to_string(),
                format!("`{}`", cleaned.replace('`', "")),
                "-".to_string(),
            )),
        }
    }
    if rows.is_empty() {
        return String::new();
    }
    let mut out = String::from("| 種別 | 指標（Defanged） | 備考 |\n| --- | --- | --- |\n");
    for (k, v, n) in rows {
        out.push_str(&format!(
            "| {} | {} | {} |\n",
            k.replace('|', "\\|"),
            v,
            n.replace('|', "\\|")
        ));
    }
    out
}

fn render_timeline_markdown(body: &str) -> String {
    let mut entries: Vec<(String, String, String)> = Vec::new();
    for line in body.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        let cleaned = t.strip_prefix("- ").unwrap_or(t).trim();
        let parts: Vec<&str> = cleaned.split('|').map(|s| s.trim()).collect();
        match parts.as_slice() {
            [ts, phase, detail @ ..] => {
                entries.push((
                    (*ts).to_string(),
                    (*phase).to_string(),
                    detail.join(" / "),
                ));
            }
            _ => entries.push((cleaned.to_string(), "-".to_string(), String::new())),
        }
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    if entries.is_empty() {
        return String::new();
    }
    let mut out = String::from("| 時刻 | フェーズ | イベント |\n| --- | --- | --- |\n");
    for (ts, phase, detail) in entries {
        out.push_str(&format!(
            "| `{}` | {} | {} |\n",
            ts.replace('`', ""),
            phase.replace('|', "\\|"),
            detail.replace('|', "\\|")
        ));
    }
    out
}

fn is_external_audience(audience: Option<&str>) -> bool {
    audience.is_some_and(|a| {
        matches!(
            a.trim().to_ascii_lowercase().as_str(),
            "external" | "public" | "client" | "customer" | "社外" | "公開"
        )
    })
}

fn apply_inline_redactions(line: &str, external: bool) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(start) = rest.find("[redacted:") {
        out.push_str(&rest[..start]);
        let after = &rest[start + "[redacted:".len()..];
        if let Some(end) = after.find(']') {
            if external {
                out.push_str("[REDACTED]");
            } else {
                out.push_str(after[..end].trim());
            }
            rest = &after[end + 1..];
        } else {
            out.push_str("[redacted:");
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

/// Preprocess security Markdown containers (`:::finding`, `:::finding-summary`, `:::ioc`, `:::timeline`, `:::internal-only`, `:::redacted`).
pub fn preprocess_security_markdown(markdown: &str) -> Option<String> {
    preprocess_security_markdown_with_audience(markdown, None)
}

/// Preprocess security Markdown containers with an optional `audience` (`internal` | `external`).
pub fn preprocess_security_markdown_with_audience(
    markdown: &str,
    audience: Option<&str>,
) -> Option<String> {
    let has_any = markdown.contains(":::finding")
        || markdown.contains("```finding-summary")
        || markdown.contains(":::ioc")
        || markdown.contains(":::timeline")
        || markdown.contains(":::internal-only")
        || markdown.contains(":::redacted")
        || markdown.contains("[redacted:");
    if !has_any {
        return None;
    }

    let external = is_external_audience(audience);

    // Pass 1: Normalize containers (`:::finding`, `:::ioc`, `:::timeline`, `:::internal-only`, `:::redacted`)
    let mut pass1 = String::with_capacity(markdown.len());
    let mut active_container: Option<&'static str> = None;
    let mut container_buf = String::new();

    for raw_line in markdown.lines() {
        let line = if raw_line.contains("[redacted:") {
            std::borrow::Cow::Owned(apply_inline_redactions(raw_line, external))
        } else {
            std::borrow::Cow::Borrowed(raw_line)
        };
        let trimmed = line.trim();
        if active_container.is_none() {
            if trimmed == ":::finding" || trimmed == ":::vuln" {
                active_container = Some("finding");
                container_buf.clear();
            } else if trimmed == ":::finding-summary" {
                pass1.push_str("```finding-summary\n```\n");
            } else if trimmed == ":::ioc" || trimmed.starts_with(":::ioc ") {
                active_container = Some("ioc");
                container_buf.clear();
            } else if trimmed == ":::timeline" || trimmed.starts_with(":::timeline ") {
                active_container = Some("timeline");
                container_buf.clear();
            } else if trimmed == ":::internal-only" {
                active_container = Some("internal-only");
                container_buf.clear();
            } else if trimmed == ":::redacted" {
                active_container = Some("redacted");
                container_buf.clear();
            } else {
                pass1.push_str(&line);
                pass1.push('\n');
            }
        } else if trimmed == ":::" {
            match active_container.take() {
                Some("finding") => {
                    pass1.push_str("```finding\n");
                    pass1.push_str(&container_buf);
                    if !container_buf.ends_with('\n') {
                        pass1.push('\n');
                    }
                    pass1.push_str("```\n");
                }
                Some("ioc") => {
                    pass1.push_str(&render_ioc_table_markdown(&container_buf));
                }
                Some("timeline") => {
                    pass1.push_str(&render_timeline_markdown(&container_buf));
                }
                Some("internal-only") => {
                    if !external {
                        pass1.push_str("> [!NOTE] Internal Only\n");
                        for l in container_buf.lines() {
                            pass1.push_str(&format!("> {l}\n"));
                        }
                    }
                }
                Some("redacted") => {
                    if external {
                        pass1.push_str("[REDACTED]\n");
                    } else {
                        pass1.push_str(&container_buf);
                    }
                }
                _ => {}
            }
            container_buf.clear();
        } else {
            container_buf.push_str(&line);
            container_buf.push('\n');
        }
    }
    if let Some(kind) = active_container {
        pass1.push_str(&format!(":::{kind}\n{container_buf}"));
    }

    // Pass 2: Expand ```finding-summary``` using all findings in pass1
    if !pass1.contains("```finding-summary") {
        return Some(pass1);
    }
    let findings = collect_findings(&pass1);
    let summary_md = render_finding_summary_markdown(&findings);
    let mut out = String::with_capacity(pass1.len() + summary_md.len());
    let mut in_summary = false;
    for line in pass1.lines() {
        let trimmed = line.trim();
        if !in_summary && trimmed == "```finding-summary" {
            in_summary = true;
            out.push_str(&summary_md);
        } else if in_summary {
            if trimmed.starts_with("```") {
                in_summary = false;
            }
        } else {
            out.push_str(line);
            out.push('\n');
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evaluates_cvss_v31_and_v40_vectors() {
        let v3 = evaluate_cvss("CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:H/I:H/A:H").unwrap();
        assert_eq!(v3.version, "3.1");
        assert!((v3.score - 9.8).abs() < 0.01);
        assert_eq!(v3.severity, SeverityRating::Critical);

        let v3_scope = evaluate_cvss("CVSS:3.1/AV:N/AC:L/PR:L/UI:R/S:C/C:L/I:L/A:N").unwrap();
        assert!((v3_scope.score - 5.4).abs() < 0.01);
        assert_eq!(v3_scope.severity, SeverityRating::Medium);

        let v4 = evaluate_cvss(
            "CVSS:4.0/AV:N/AC:L/AT:N/PR:N/UI:N/VC:H/VI:H/VA:N/SC:N/SI:N/SA:N",
        )
        .unwrap();
        assert_eq!(v4.version, "4.0");
        assert!(v4.score >= 8.0);
        assert!(matches!(
            v4.severity,
            SeverityRating::High | SeverityRating::Critical
        ));
    }

    #[test]
    fn renders_finding_summary_ioc_and_timeline() {
        let md = "\
# Report

:::finding-summary

:::finding
id: VULN-001
title: Auth Bypass
cvss: CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:H/I:H/A:H
cwe: CWE-287
status: open
:::

:::ioc
- URL | hxxps://evil[.]example/login | Phishing page
- IPv4 | 192.0.2[.]10 | C2
:::

:::timeline
- 2026-12-01T14:30:00Z | Containment | Isolated host
- 2026-12-01T10:00:00Z | Detection | EDR alert
:::
";
        let processed = preprocess_security_markdown(md).unwrap();
        assert!(processed.contains("| Critical | 1 |"));
        assert!(processed.contains("| VULN-001 | Auth Bypass | Critical | 9.8 | open | CWE-287 |"));
        assert!(processed.contains("`hxxps://evil[.]example/login`"));
        let det_pos = processed.find("2026-12-01T10:00:00Z").unwrap();
        let iso_pos = processed.find("2026-12-01T14:30:00Z").unwrap();
        assert!(det_pos < iso_pos, "timeline should be sorted chronologically");
    }

    #[test]
    fn audience_redaction_controls_internal_only_and_redacted_blocks() {
        let md = "\
Host: [redacted: 10.24.1.55]

:::internal-only
Debug trace token=secret
:::

:::redacted
Internal customer ID: CUST-999
:::
";
        let internal = preprocess_security_markdown_with_audience(md, Some("internal")).unwrap();
        assert!(internal.contains("10.24.1.55"));
        assert!(internal.contains("Internal Only"));
        assert!(internal.contains("CUST-999"));

        let external = preprocess_security_markdown_with_audience(md, Some("external")).unwrap();
        assert!(external.contains("Host: [REDACTED]"));
        assert!(!external.contains("10.24.1.55"));
        assert!(!external.contains("Debug trace"));
        assert!(!external.contains("CUST-999"));
        assert!(external.contains("[REDACTED]"));
    }
}
