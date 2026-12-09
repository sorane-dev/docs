// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! International Standards Authoring (ISO/IEC, IETF, ITU-T, JIS) support:
//! - Phase S1: Standards Markup DOCX native tables (`terms` ISO 10241-1, `references` / `normative-refs`,
//!   `itu-header`, `iana`, `conformance` / `ics` / `pics`) + SDO Normative Linter
//!   (`diagnose_standards_document` covering ISO/IEC Directives Part 2, IETF RFC 2119/8174,
//!   ITU-T conventions, reference resolution, and ABNF/CDDL undefined rule detection)
//! - Phase S2: ISO/IEC Ballot Commenting Template XLSX <-> Vault bidirectional sync & merge
//! - Phase S3: Pure-Rust IETF `xml2rfc v3` (`<rfc version="3">`) XML exporter with automatic
//!   `<bcp14>` keyword tagging and 72-column RFC ASCII `bitfield` packet diagrams.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use ibis_doc_model::FlowAlign;
use ibis_doc_model::sheet_calc::sheet_of_slide;
use serde::{Deserialize, Serialize};

use super::spec_blocks::SpecTable;
use crate::Error;

// ============================================================================
// Phase S1: Standards Markup Blocks (DOCX Native Tables)
// ============================================================================

pub(super) fn is_standards_table_block(lang: &str) -> bool {
    matches!(
        lang,
        "terms"
            | "glossary"
            | "references"
            | "normative-refs"
            | "itu-header"
            | "iana"
            | "conformance"
            | "ics"
            | "pics"
    )
}

pub(super) fn render_standards_docx_table(lang: &str, content: &str) -> Option<SpecTable> {
    match lang {
        "terms" | "glossary" => render_terms_table(content),
        "references" | "normative-refs" => render_references_table(content),
        "itu-header" => render_itu_header_table(content),
        "iana" => render_iana_table(content),
        "conformance" | "ics" | "pics" => render_conformance_table(content),
        _ => None,
    }
}

#[derive(Debug, Clone, Deserialize)]
struct TermsSpec {
    #[serde(default)]
    entries: Vec<TermEntry>,
    #[serde(default)]
    terms: Vec<TermEntry>,
}

#[derive(Debug, Clone, Deserialize)]
struct TermEntry {
    #[serde(default)]
    id: Option<String>,
    term: String,
    #[serde(default)]
    admitted: Vec<String>,
    #[serde(default)]
    deprecated: Vec<String>,
    definition: String,
    #[serde(default)]
    notes: Vec<String>,
    #[serde(default)]
    source: Option<String>,
}

fn render_terms_table(content: &str) -> Option<SpecTable> {
    let spec: TermsSpec = serde_saphyr::from_str(content).ok()?;
    let list: Vec<TermEntry> = if !spec.entries.is_empty() {
        spec.entries
    } else {
        spec.terms
    };
    if list.is_empty() {
        return None;
    }
    let mut rows = Vec::new();
    for (idx, e) in list.into_iter().enumerate() {
        let num = e.id.unwrap_or_else(|| format!("3.{}", idx + 1));
        let mut term_col = format!("**{}**", e.term);
        if !e.admitted.is_empty() {
            term_col.push_str(&format!(" (許容: {})", e.admitted.join(", ")));
        }
        if !e.deprecated.is_empty() {
            term_col.push_str(&format!(" [非推奨: {}]", e.deprecated.join(", ")));
        }
        let mut def_col = e.definition;
        for (ni, note) in e.notes.iter().enumerate() {
            def_col.push_str(&format!(" / Note {} to entry: {note}", ni + 1));
        }
        if let Some(src) = e.source {
            def_col.push_str(&format!(" [SOURCE: {src}]"));
        }
        rows.push(vec![format!("`{num}`"), term_col, def_col]);
    }
    Some(SpecTable {
        headers: vec![
            "Clause".to_owned(),
            "用語 (Term)".to_owned(),
            "定義・注記・出典 (ISO 10241-1)".to_owned(),
        ],
        alignments: vec![
            Some(FlowAlign::Center),
            Some(FlowAlign::Left),
            Some(FlowAlign::Left),
        ],
        rows,
    })
}

#[derive(Debug, Clone, Deserialize)]
pub struct StandardReference {
    pub id: String,
    #[serde(default)]
    pub standard: String,
    pub title: String,
    #[serde(default = "default_ref_kind")]
    pub kind: String, // normative | informative
    #[serde(default)]
    pub date: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
}

fn default_ref_kind() -> String {
    "normative".to_owned()
}

#[derive(Debug, Clone, Deserialize)]
struct ReferencesSpec {
    #[serde(default)]
    references: Vec<StandardReference>,
    #[serde(default)]
    normative: Vec<StandardReference>,
    #[serde(default)]
    informative: Vec<StandardReference>,
}

/// Resolves a canonical official URL for well-known SDO identifiers when omitted.
pub fn canonical_standard_url(standard: &str) -> Option<String> {
    let s = standard.trim();
    let up = s.to_ascii_uppercase();
    if let Some(rest) = up.strip_prefix("RFC ") {
        let num: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        if !num.is_empty() {
            return Some(format!("https://www.rfc-editor.org/info/rfc{num}"));
        }
    }
    if let Some(rest) = up.strip_prefix("RFC") {
        let num: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        if !num.is_empty() {
            return Some(format!("https://www.rfc-editor.org/info/rfc{num}"));
        }
    }
    if let Some(rest) = up.strip_prefix("ITU-T ") {
        let code = rest.split_whitespace().next().unwrap_or("");
        if !code.is_empty() {
            return Some(format!("https://www.itu.int/rec/T-REC-{code}"));
        }
    }
    if up.starts_with("ISO/IEC ") || up.starts_with("ISO ") {
        let query = s.replace(' ', "%20");
        return Some(format!("https://www.iso.org/search.html?q={query}"));
    }
    if let Some(rest) = up.strip_prefix("FIPS ") {
        let num: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        if !num.is_empty() {
            return Some(format!("https://csrc.nist.gov/pubs/fips/{num}/final"));
        }
    }
    None
}

fn parse_references_block(content: &str) -> Vec<StandardReference> {
    if let Ok(spec) = serde_saphyr::from_str::<ReferencesSpec>(content) {
        let mut all = Vec::new();
        all.extend(spec.references);
        for mut r in spec.normative {
            r.kind = "normative".to_owned();
            all.push(r);
        }
        for mut r in spec.informative {
            r.kind = "informative".to_owned();
            all.push(r);
        }
        if !all.is_empty() {
            return all;
        }
    }
    serde_saphyr::from_str::<Vec<StandardReference>>(content).unwrap_or_default()
}

fn render_references_table(content: &str) -> Option<SpecTable> {
    let refs = parse_references_block(content);
    if refs.is_empty() {
        return None;
    }
    let rows = refs
        .into_iter()
        .map(|r| {
            let std_label = if r.standard.is_empty() {
                r.id.clone()
            } else {
                r.standard.clone()
            };
            let url = r.url.or_else(|| canonical_standard_url(&std_label));
            let title_cell = if let Some(u) = url {
                format!("[{}]({u})", r.title)
            } else {
                r.title
            };
            let kind_badge = if r.kind.eq_ignore_ascii_case("informative") {
                "Informative"
            } else {
                "**Normative**"
            };
            vec![
                format!("`{}`", r.id),
                kind_badge.to_owned(),
                std_label,
                title_cell,
                r.date.unwrap_or_else(|| "undated".to_owned()),
            ]
        })
        .collect();
    Some(SpecTable {
        headers: vec![
            "Ref ID".to_owned(),
            "区分".to_owned(),
            "標準番号".to_owned(),
            "タイトル".to_owned(),
            "発行年/版".to_owned(),
        ],
        alignments: vec![
            Some(FlowAlign::Left),
            Some(FlowAlign::Center),
            Some(FlowAlign::Left),
            Some(FlowAlign::Left),
            Some(FlowAlign::Center),
        ],
        rows,
    })
}

#[derive(Debug, Clone, Deserialize)]
struct ItuHeaderSpec {
    #[serde(default)]
    sg: String,
    #[serde(default)]
    question: String,
    #[serde(default)]
    document_id: String,
    #[serde(default)]
    source: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    purpose: String,
    #[serde(default)]
    contact: String,
    #[serde(default)]
    date: String,
    #[serde(default)]
    keywords: Vec<String>,
}

fn render_itu_header_table(content: &str) -> Option<SpecTable> {
    let spec: ItuHeaderSpec = serde_saphyr::from_str(content).ok()?;
    if spec.title.is_empty() && spec.sg.is_empty() {
        return None;
    }
    let mut rows = vec![
        vec!["**Study Group / Question**".to_owned(), format!("{} / {}", spec.sg, spec.question)],
        vec!["**Document ID / Date**".to_owned(), format!("`{}` ({})", spec.document_id, spec.date)],
        vec!["**Source**".to_owned(), spec.source],
        vec!["**Title**".to_owned(), format!("**{}**", spec.title)],
        vec!["**Purpose**".to_owned(), spec.purpose],
        vec!["**Contact**".to_owned(), spec.contact],
    ];
    if !spec.keywords.is_empty() {
        rows.push(vec!["**Keywords**".to_owned(), spec.keywords.join(", ")]);
    }
    Some(SpecTable {
        headers: vec!["ITU-T Contribution Header".to_owned(), "Value".to_owned()],
        alignments: vec![Some(FlowAlign::Left), Some(FlowAlign::Left)],
        rows,
    })
}

#[derive(Debug, Clone, Deserialize)]
struct IanaSpec {
    #[serde(default)]
    registry: String,
    #[serde(default)]
    entries: Vec<IanaEntry>,
}

#[derive(Debug, Clone, Deserialize)]
struct IanaEntry {
    value: String,
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    reference: String,
}

fn render_iana_table(content: &str) -> Option<SpecTable> {
    let spec: IanaSpec = serde_saphyr::from_str(content).ok()?;
    if spec.entries.is_empty() {
        return None;
    }
    let mut rows = Vec::new();
    if !spec.registry.is_empty() {
        rows.push(vec![
            "**Registry**".to_owned(),
            format!("**{}**", spec.registry),
            "—".to_owned(),
            "—".to_owned(),
        ]);
    }
    for e in spec.entries {
        rows.push(vec![format!("`{}`", e.value), e.name, e.description, e.reference]);
    }
    Some(SpecTable {
        headers: vec![
            "Value / Code".to_owned(),
            "Name".to_owned(),
            "Description".to_owned(),
            "Reference".to_owned(),
        ],
        alignments: vec![
            Some(FlowAlign::Center),
            Some(FlowAlign::Left),
            Some(FlowAlign::Left),
            Some(FlowAlign::Left),
        ],
        rows,
    })
}

#[derive(Debug, Clone, Deserialize)]
struct ConformanceSpec {
    #[serde(default)]
    items: Vec<ConformanceItem>,
}

#[derive(Debug, Clone, Deserialize)]
struct ConformanceItem {
    id: String,
    #[serde(default)]
    clause: String,
    requirement: String,
    #[serde(default = "default_m")]
    status: String, // M | O | C
    #[serde(default)]
    support: String,
}

fn default_m() -> String {
    "M".to_owned()
}

fn render_conformance_table(content: &str) -> Option<SpecTable> {
    let spec: ConformanceSpec = serde_saphyr::from_str(content).ok()?;
    if spec.items.is_empty() {
        return None;
    }
    let rows = spec
        .items
        .into_iter()
        .map(|it| {
            vec![
                format!("`{}`", it.id),
                it.clause,
                it.requirement,
                format!("**{}**", it.status),
                if it.support.is_empty() { "[ ] Yes / [ ] No".to_owned() } else { it.support },
            ]
        })
        .collect();
    Some(SpecTable {
        headers: vec![
            "ICS ID".to_owned(),
            "Clause".to_owned(),
            "Requirement".to_owned(),
            "Status".to_owned(),
            "Support".to_owned(),
        ],
        alignments: vec![
            Some(FlowAlign::Center),
            Some(FlowAlign::Center),
            Some(FlowAlign::Left),
            Some(FlowAlign::Center),
            Some(FlowAlign::Center),
        ],
        rows,
    })
}

// ============================================================================
// Phase S1: SDO Normative Linter (diagnose_standards_document)
// ============================================================================

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct StandardsDiagnostic {
    pub severity: &'static str, // "error" | "warning"
    pub kind: &'static str,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suggestion: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct StandardsDiagnosticsReport {
    pub profile: String,
    pub normative_citations: Vec<String>,
    pub informative_citations: Vec<String>,
    pub defined_references: Vec<String>,
    pub diagnostics: Vec<StandardsDiagnostic>,
}

#[derive(Debug, Clone, Deserialize)]
struct StandardsFrontmatter {
    #[serde(default)]
    standard_profile: Option<String>,
    #[serde(default)]
    docname: Option<String>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    abbrev: Option<String>,
    #[serde(default)]
    category: Option<String>,
    #[serde(default)]
    ipr: Option<String>,
    #[serde(default)]
    date: Option<String>,
    #[serde(default)]
    area: Option<String>,
    #[serde(default)]
    workgroup: Option<String>,
    #[serde(default)]
    authors: Vec<IetfAuthor>,
}

#[derive(Debug, Clone, Deserialize)]
struct IetfAuthor {
    fullname: String,
    #[serde(default)]
    initials: Option<String>,
    #[serde(default)]
    surname: Option<String>,
    #[serde(default)]
    organization: Option<String>,
    #[serde(default)]
    email: Option<String>,
}

fn extract_citations(line: &str, normative: &mut BTreeSet<String>, informative: &mut BTreeSet<String>) {
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if i + 1 < bytes.len() && bytes[i] == b'[' && bytes[i + 1] == b'[' {
            if let Some(end_rel) = line[i + 2..].find("]]") {
                let id = line[i + 2..i + 2 + end_rel].trim();
                if is_valid_ref_id(id) {
                    normative.insert(id.to_owned());
                }
                i += 4 + end_rel;
                continue;
            }
        } else if bytes[i] == b'[' {
            if let Some(end_rel) = line[i + 1..].find(']') {
                let after = i + 2 + end_rel;
                // Skip Markdown links `[text](url)` and footnotes `[^1]`
                let is_link = after < bytes.len() && (bytes[after] == b'(' || bytes[after] == b'[');
                let id = line[i + 1..i + 1 + end_rel].trim();
                if !is_link && !id.starts_with('^') && !id.starts_with('!') && is_valid_ref_id(id) {
                    informative.insert(id.to_owned());
                }
                i = after;
                continue;
            }
        }
        i += 1;
    }
}

fn is_valid_ref_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 40
        && !id.contains(' ')
        && id.chars().any(|c| c.is_ascii_alphanumeric())
        && id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':'))
        && (id.starts_with("RFC")
            || id.starts_with("ISO")
            || id.starts_with("IEC")
            || id.starts_with("ITU")
            || id.starts_with("JIS")
            || id.starts_with("FIPS")
            || id.starts_with("I-D.")
            || id.starts_with("W3C")
            || id.starts_with("BCP"))
}

fn check_abnf_or_cddl_rules(lang: &str, body: &str, diagnostics: &mut Vec<StandardsDiagnostic>) {
    let mut defined: BTreeSet<String> = BTreeSet::new();
    let mut referenced: BTreeSet<String> = BTreeSet::new();

    for line in body.lines() {
        let code = line.split(';').next().unwrap_or("").trim();
        if code.is_empty() {
            continue;
        }
        let split = if lang == "abnf" {
            code.split_once("=/").or_else(|| code.split_once('='))
        } else {
            code.split_once("/=").or_else(|| code.split_once('='))
        };
        if let Some((lhs, rhs)) = split {
            let name = lhs.trim().trim_start_matches('$');
            if !name.is_empty() {
                defined.insert(if lang == "abnf" {
                    name.to_ascii_lowercase()
                } else {
                    name.to_owned()
                });
            }
            // Extract identifier tokens on RHS outside quotes
            let mut in_quote = false;
            let mut cur = String::new();
            for ch in rhs.chars() {
                if ch == '"' || ch == '\'' {
                    in_quote = !in_quote;
                    if !cur.is_empty() {
                        referenced.insert(std::mem::take(&mut cur));
                    }
                    continue;
                }
                if in_quote {
                    continue;
                }
                if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                    cur.push(ch);
                } else if !cur.is_empty() {
                    referenced.insert(std::mem::take(&mut cur));
                }
            }
            if !cur.is_empty() {
                referenced.insert(cur);
            }
        }
    }

    let builtins: &[&str] = if lang == "abnf" {
        &[
            "alpha", "bit", "char", "cr", "crlf", "ctl", "digit", "dquote", "hexdig", "htab",
            "lf", "lwsp", "octet", "sp", "vchar", "wsp",
        ]
    } else {
        &[
            "any", "bool", "bstr", "bytes", "false", "float", "float16", "float32", "float64",
            "int", "nint", "null", "number", "text", "true", "tstr", "uint", "undefined", "uri",
            "b64url", "tdate", "time", "regexp",
        ]
    };
    let builtin_set: BTreeSet<&str> = builtins.iter().copied().collect();

    for raw_ref in referenced {
        if raw_ref.chars().all(|c| c.is_ascii_digit())
            || raw_ref.starts_with("0x")
            || raw_ref.starts_with("x") && raw_ref[1..].chars().all(|c| c.is_ascii_hexdigit())
            || raw_ref.starts_with("d") && raw_ref[1..].chars().all(|c| c.is_ascii_digit())
        {
            continue;
        }
        let norm = if lang == "abnf" {
            raw_ref.to_ascii_lowercase()
        } else {
            raw_ref.clone()
        };
        if !defined.contains(&norm) && !builtin_set.contains(norm.as_str()) {
            diagnostics.push(StandardsDiagnostic {
                severity: "warning",
                kind: if lang == "abnf" {
                    "abnf_undefined_rule"
                } else {
                    "cddl_undefined_rule"
                },
                message: format!("{lang} 構文内で未定義のルール `{raw_ref}` が参照されています。"),
                suggestion: Some(format!("`{raw_ref} = ...` の定義を同ブロック内に追加してください。")),
            });
        }
    }
}

/// Diagnoses an international standard draft against ISO/IEC Directives Part 2,
/// IETF RFC 2119/8174, or ITU-T Author's Guide rules, plus reference & ABNF/CDDL checks.
pub fn diagnose_standards_document(markdown: &str) -> StandardsDiagnosticsReport {
    let trimmed = markdown.trim_start_matches('\u{feff}').trim_start();
    let (fm_opt, body) = super::roundtrip::frontmatter(trimmed)
        .map_or((None, trimmed), |(m, b)| (Some(m), b));
    let fm: Option<StandardsFrontmatter> = fm_opt.and_then(|s| serde_saphyr::from_str(s).ok());

    let profile = fm
        .as_ref()
        .and_then(|f| f.standard_profile.clone())
        .unwrap_or_else(|| {
            if body.contains("```itu-header") {
                "itu-t".to_owned()
            } else if fm.as_ref().and_then(|f| f.docname.as_ref()).is_some()
                || body.contains("RFC 2119")
            {
                "ietf-rfc".to_owned()
            } else {
                "iso-iec".to_owned()
            }
        })
        .to_ascii_lowercase();

    let mut diagnostics = Vec::new();
    let mut normative_citations = BTreeSet::new();
    let mut informative_citations = BTreeSet::new();
    let mut defined_refs = BTreeSet::new();
    let mut headings: Vec<String> = Vec::new();
    let mut has_itu_header = false;
    let mut uses_bcp14_keywords = false;

    let mut in_fence = false;
    let mut fence_lang = String::new();
    let mut fence_body = String::new();

    for line in body.lines() {
        let t = line.trim();
        if t.starts_with("```") {
            if !in_fence {
                in_fence = true;
                fence_lang = t
                    .trim_start_matches('`')
                    .split_whitespace()
                    .next()
                    .unwrap_or("")
                    .to_ascii_lowercase();
                fence_body.clear();
            } else {
                match fence_lang.as_str() {
                    "references" | "normative-refs" => {
                        for r in parse_references_block(&fence_body) {
                            defined_refs.insert(r.id);
                        }
                    }
                    "itu-header" => has_itu_header = true,
                    "abnf" | "cddl" => check_abnf_or_cddl_rules(&fence_lang, &fence_body, &mut diagnostics),
                    _ => {}
                }
                in_fence = false;
                fence_lang.clear();
                fence_body.clear();
            }
            continue;
        }
        if in_fence {
            fence_body.push_str(line);
            fence_body.push('\n');
            continue;
        }

        if t.starts_with('#') {
            headings.push(t.trim_start_matches('#').trim().to_ascii_lowercase());
        }
        extract_citations(t, &mut normative_citations, &mut informative_citations);

        // BCP 14 keyword detection
        if t.split(|c: char| !c.is_ascii_alphabetic()).any(|w| {
            matches!(w, "MUST" | "SHALL" | "SHOULD" | "RECOMMENDED" | "REQUIRED")
        }) {
            uses_bcp14_keywords = true;
        }

        // ISO/IEC Directives Part 2 checks
        if profile == "iso-iec" {
            let is_note_or_example = t.starts_with("NOTE")
                || t.starts_with("Note")
                || t.starts_with("EXAMPLE")
                || t.starts_with("> [!NOTE]")
                || t.starts_with("> NOTE");
            if is_note_or_example
                && t.to_ascii_lowercase()
                    .split(|c: char| !c.is_ascii_alphabetic())
                    .any(|w| w == "shall")
            {
                diagnostics.push(StandardsDiagnostic {
                    severity: "error",
                    kind: "iso_shall_in_note_or_example",
                    message: format!("ISO/IEC Directives Part 2 違反: NOTE/EXAMPLE 内に規範語 `shall` が含まれています: \"{t}\""),
                    suggestion: Some("NOTE/EXAMPLE 内では `shall` を使わず、`is` / `can` / `may` 等に書き換えてください。".to_owned()),
                });
            }
            if t.split(|c: char| !c.is_ascii_alphabetic()).any(|w| w == "MUST") {
                diagnostics.push(StandardsDiagnostic {
                    severity: "warning",
                    kind: "iso_forbids_must",
                    message: format!("ISO/IEC Directives Part 2 では `MUST` ではなく `shall` を使用します: \"{t}\""),
                    suggestion: Some("要件記述の `MUST` / `MUST NOT` を `shall` / `shall not` に置換してください。".to_owned()),
                });
            }
        }
    }

    // Undefined citations check (all profiles)
    for cite in normative_citations.union(&informative_citations) {
        if !defined_refs.contains(cite) {
            diagnostics.push(StandardsDiagnostic {
                severity: "error",
                kind: "undefined_reference",
                message: format!("引用 `[{cite}]` が `references` ブロックに未定義です。"),
                suggestion: Some(format!("` ```references ` ブロックに `id: {cite}` のエントリを追加してください。")),
            });
        }
    }

    // Profile-specific mandatory section checks
    let has_heading = |needle: &str| headings.iter().any(|h| h.contains(needle));
    match profile.as_str() {
        "iso-iec" => {
            for (needle, label) in [
                ("scope", "Clause 1 Scope"),
                ("normative reference", "Clause 2 Normative references"),
                ("terms and definition", "Clause 3 Terms and definitions"),
            ] {
                if !has_heading(needle) {
                    diagnostics.push(StandardsDiagnostic {
                        severity: "warning",
                        kind: "iso_missing_mandatory_clause",
                        message: format!("ISO/IEC 必須箇条（{label}）が見当たりません。"),
                        suggestion: Some(format!("`## {label}` セクションを追加してください。")),
                    });
                }
            }
        }
        "ietf-rfc" => {
            if uses_bcp14_keywords && !body.contains("RFC 2119") && !body.contains("RFC2119") && !body.contains("BCP 14") {
                diagnostics.push(StandardsDiagnostic {
                    severity: "warning",
                    kind: "ietf_missing_bcp14_boilerplate",
                    message: "規範語（MUST/SHOULD 等）が使用されていますが、RFC 2119 / RFC 8174 (BCP 14) の言及がありません。".to_owned(),
                    suggestion: Some("Conventions 節に RFC 2119 / RFC 8174 ボイラープレートと `[[RFC2119]]` を追加してください。".to_owned()),
                });
            }
            if !has_heading("security consideration") {
                diagnostics.push(StandardsDiagnostic {
                    severity: "warning",
                    kind: "ietf_missing_security_considerations",
                    message: "IETF Internet-Draft 必須の `Security Considerations` 節がありません。".to_owned(),
                    suggestion: Some("`## Security Considerations` セクションを追加してください。".to_owned()),
                });
            }
            if !has_heading("iana consideration") {
                diagnostics.push(StandardsDiagnostic {
                    severity: "warning",
                    kind: "ietf_missing_iana_considerations",
                    message: "IETF Internet-Draft 推奨の `IANA Considerations` 節がありません。".to_owned(),
                    suggestion: Some("登録不要の場合でも `## IANA Considerations`（This document has no IANA actions.）を追加してください。".to_owned()),
                });
            }
        }
        "itu-t" => {
            if !has_itu_header {
                diagnostics.push(StandardsDiagnostic {
                    severity: "warning",
                    kind: "itu_missing_header",
                    message: "ITU-T 寄書ヘッダ（` ```itu-header `）が未設定です。".to_owned(),
                    suggestion: Some("Study Group / Question / Source / Title を記した `itu-header` ブロックを追加してください。".to_owned()),
                });
            }
        }
        _ => {}
    }

    StandardsDiagnosticsReport {
        profile,
        normative_citations: normative_citations.into_iter().collect(),
        informative_citations: informative_citations.into_iter().collect(),
        defined_references: defined_refs.into_iter().collect(),
        diagnostics,
    }
}

// ============================================================================
// Phase S2: ISO/IEC Ballot Commenting Template XLSX <-> Vault Sync
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BallotComment {
    pub comment_id: String,
    pub mb_nc: String, // e.g. "JP", "US", "DE"
    #[serde(default)]
    pub line_number: String,
    pub clause: String,
    #[serde(default)]
    pub element: String, // Paragraph / Figure / Table
    pub comment_type: String, // ge | te | ed
    pub comment: String,
    #[serde(default)]
    pub proposed_change: String,
    #[serde(default = "default_disposition")]
    pub disposition: String, // Pending | Accepted | Accepted in principle | Noted | Rejected
    #[serde(default)]
    pub observations: String, // Observations of the secretariat
}

fn default_disposition() -> String {
    "Pending".to_owned()
}

fn cell_esc(s: &str) -> String {
    s.replace('|', "｜")
        .replace("\r\n", "\\n")
        .replace('\n', "\\n")
}

/// Exports ISO/IEC ballot comments to an official ISO Commenting Template compatible `.xlsx`.
pub fn export_iso_ballot_comments_xlsx(
    comments: &[BallotComment],
    type_filter: Option<&str>,
) -> Result<Vec<u8>, Error> {
    let filtered: Vec<&BallotComment> = comments
        .iter()
        .filter(|c| {
            type_filter
                .map(|t| c.comment_type.eq_ignore_ascii_case(t))
                .unwrap_or(true)
        })
        .collect();

    let mut md = String::from(
        "---\ntype: workbook\n---\n\n# ISO Commenting Template\n\n\
         | Comment ID | MB/NC | Line number | Clause/Subclause | Paragraph/Figure/Table | Type of comment | Comments | Proposed change | Disposition | Observations of the secretariat |\n\
         | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |\n",
    );
    for c in filtered {
        md.push_str(&format!(
            "| {} | {} | {} | {} | {} | {} | {} | {} | {} | {} |\n",
            cell_esc(&c.comment_id),
            cell_esc(&c.mb_nc),
            cell_esc(&c.line_number),
            cell_esc(&c.clause),
            cell_esc(&c.element),
            cell_esc(&c.comment_type),
            cell_esc(&c.comment),
            cell_esc(&c.proposed_change),
            cell_esc(&c.disposition),
            cell_esc(&c.observations),
        ));
    }
    let opened = super::open_markdown_workbook(md.into_bytes())?;
    opened
        .source
        .save(&opened.presentation, crate::SaveOptions::default())
}

/// Imports an ISO/IEC Commenting Template `.xlsx` into structured `BallotComment` entries.
pub fn import_iso_ballot_comments_xlsx(xlsx_bytes: &[u8]) -> Result<Vec<BallotComment>, Error> {
    let pres = crate::read_xlsx(xlsx_bytes)?;
    let mut out = Vec::new();
    for slide in &pres.slides {
        let Some(sheet) = sheet_of_slide(slide) else {
            continue;
        };
        let mut by_row: BTreeMap<u32, BTreeMap<u32, String>> = BTreeMap::new();
        for cell in &sheet.cells {
            let txt = cell.text.trim().to_owned();
            if !txt.is_empty() {
                by_row.entry(cell.row).or_default().insert(cell.column, txt);
            }
        }
        let mut header_row = None;
        let mut col_map: HashMap<&'static str, u32> = HashMap::new();
        for (&r_idx, cols) in &by_row {
            let mut probe = HashMap::new();
            for (&c_idx, raw_h) in cols {
                let h = raw_h.trim().to_ascii_lowercase();
                let key = if h.contains("comment id") || h == "id" {
                    Some("comment_id")
                } else if h.contains("mb") || h.contains("nc") || h.contains("国") {
                    Some("mb_nc")
                } else if h.contains("line") || h.contains("行") {
                    Some("line_number")
                } else if h.contains("clause") || h.contains("箇条") {
                    Some("clause")
                } else if h.contains("paragraph") || h.contains("figure") || h.contains("table") {
                    Some("element")
                } else if h.contains("type") || h.contains("種別") {
                    Some("comment_type")
                } else if h.contains("proposed") || h.contains("修正案") {
                    Some("proposed_change")
                } else if h.contains("disposition") || h.contains("採否") {
                    Some("disposition")
                } else if h.contains("observation") || h.contains("回答") {
                    Some("observations")
                } else if h.contains("comment") || h.contains("コメント") {
                    Some("comment")
                } else {
                    None
                };
                if let Some(k) = key {
                    probe.entry(k).or_insert(c_idx);
                }
            }
            if probe.contains_key("comment") && (probe.contains_key("clause") || probe.contains_key("mb_nc")) {
                header_row = Some(r_idx);
                col_map = probe;
                break;
            }
        }
        let Some(h_row) = header_row else {
            continue;
        };
        let mut seq = 1usize;
        for (_, cols) in by_row.range((h_row + 1)..) {
            let get = |k: &str| {
                col_map
                    .get(k)
                    .and_then(|c| cols.get(c))
                    .cloned()
                    .unwrap_or_default()
            };
            let comment = get("comment").replace("\\n", "\n");
            if comment.is_empty() {
                continue;
            }
            let mb_nc = get("mb_nc");
            let mut cid = get("comment_id");
            if cid.is_empty() {
                cid = format!(
                    "{}-{:03}",
                    if mb_nc.is_empty() { "MB" } else { mb_nc.as_str() },
                    seq
                );
            }
            seq += 1;
            let disp = get("disposition");
            let ctype = get("comment_type");
            out.push(BallotComment {
                comment_id: cid,
                mb_nc,
                line_number: get("line_number"),
                clause: get("clause"),
                element: get("element"),
                comment_type: if ctype.is_empty() { "ge".to_owned() } else { ctype },
                comment,
                proposed_change: get("proposed_change").replace("\\n", "\n"),
                disposition: if disp.is_empty() { default_disposition() } else { disp },
                observations: get("observations").replace("\\n", "\n"),
            });
        }
    }
    Ok(out)
}

#[derive(Debug, Clone, Serialize)]
pub struct BallotMergeReport {
    pub merged: Vec<BallotComment>,
    pub added_ids: Vec<String>,
    pub updated_ids: Vec<String>,
}

pub fn merge_ballot_comments(
    existing: &[BallotComment],
    incoming: &[BallotComment],
) -> BallotMergeReport {
    let mut map: BTreeMap<String, BallotComment> = existing
        .iter()
        .map(|c| (c.comment_id.clone(), c.clone()))
        .collect();
    let mut added_ids = Vec::new();
    let mut updated_ids = Vec::new();
    for inc in incoming {
        match map.get(&inc.comment_id) {
            None => {
                added_ids.push(inc.comment_id.clone());
                map.insert(inc.comment_id.clone(), inc.clone());
            }
            Some(prev) if prev != inc => {
                updated_ids.push(inc.comment_id.clone());
                map.insert(inc.comment_id.clone(), inc.clone());
            }
            Some(_) => {}
        }
    }
    BallotMergeReport {
        merged: map.into_values().collect(),
        added_ids,
        updated_ids,
    }
}

// ============================================================================
// Phase S3: Pure-Rust IETF xml2rfc v3 (<rfc version="3">) Exporter
// ============================================================================

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn tag_bcp14_and_xrefs(text: &str) -> String {
    let escaped = xml_escape(text);
    // Replace [[REF]] / [REF] with <xref target="REF"/>
    let mut after_xref = String::with_capacity(escaped.len() + 32);
    let bytes = escaped.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if i + 1 < bytes.len() && bytes[i] == b'[' && bytes[i + 1] == b'[' {
            if let Some(end) = escaped[i + 2..].find("]]") {
                let id = escaped[i + 2..i + 2 + end].trim();
                if is_valid_ref_id(id) {
                    after_xref.push_str(&format!("<xref target=\"{id}\"/>"));
                    i += 4 + end;
                    continue;
                }
            }
        } else if bytes[i] == b'[' {
            if let Some(end) = escaped[i + 1..].find(']') {
                let id = escaped[i + 1..i + 1 + end].trim();
                if is_valid_ref_id(id) {
                    after_xref.push_str(&format!("<xref target=\"{id}\"/>"));
                    i += 2 + end;
                    continue;
                }
            }
        }
        let ch = escaped[i..].chars().next().unwrap();
        after_xref.push(ch);
        i += ch.len_utf8();
    }

    // Wrap BCP 14 keywords in <bcp14>...</bcp14>
    let mut out = after_xref;
    for kw in [
        "MUST NOT",
        "SHALL NOT",
        "SHOULD NOT",
        "NOT RECOMMENDED",
        "MUST",
        "REQUIRED",
        "SHALL",
        "SHOULD",
        "RECOMMENDED",
        "MAY",
        "OPTIONAL",
    ] {
        let needle = format!(" {kw} ");
        let repl = format!(" <bcp14>{kw}</bcp14> ");
        out = out.replace(&needle, &repl);
    }
    out
}

/// Renders a `bitfield` / `packet` YAML block into a 72-column RFC 2360 ASCII packet diagram!
fn render_bitfield_ascii_rfc(yaml: &str) -> Option<String> {
    let val: serde_json::Value = serde_saphyr::from_str(yaml).ok()?;
    let total_bits = val.get("bits").and_then(|v| v.as_u64()).unwrap_or(32).clamp(8, 64) as usize;
    let fields = val.get("fields").and_then(|v| v.as_array())?;
    let mut out = String::new();
    // Bit ruler header (2 chars per bit)
    out.push_str(" 0                   1                   2                   3\n");
    out.push_str(" 0 1 2 3 4 5 6 7 8 9 0 1 2 3 4 5 6 7 8 9 0 1 2 3 4 5 6 7 8 9 0 1\n");
    let sep = format!("+{}+\n", "-".repeat((total_bits * 2).saturating_sub(1)));
    out.push_str(&sep);
    let mut cur_bits = 0usize;
    let mut row = String::from("|");
    for f in fields {
        let name = f.get("name").and_then(|v| v.as_str()).unwrap_or("field");
        let bits = f.get("bits").and_then(|v| v.as_u64()).unwrap_or(8) as usize;
        if cur_bits + bits > total_bits && cur_bits > 0 {
            out.push_str(&row);
            out.push('\n');
            out.push_str(&sep);
            row = String::from("|");
            cur_bits = 0;
        }
        let width = (bits * 2).saturating_sub(1).max(1);
        let label = if name.len() > width {
            &name[..width]
        } else {
            name
        };
        let pad_l = (width - label.len()) / 2;
        let pad_r = width - label.len() - pad_l;
        row.push_str(&" ".repeat(pad_l));
        row.push_str(label);
        row.push_str(&" ".repeat(pad_r));
        row.push('|');
        cur_bits += bits;
        if cur_bits >= total_bits {
            out.push_str(&row);
            out.push('\n');
            out.push_str(&sep);
            row = String::from("|");
            cur_bits = 0;
        }
    }
    if cur_bits > 0 {
        out.push_str(&row);
        out.push('\n');
        out.push_str(&sep);
    }
    Some(out)
}

/// Exports a Markdown Internet-Draft to valid IETF `xml2rfc v3` (`<rfc version="3">`) XML.
pub fn export_ietf_xml2rfc_v3(markdown: &str) -> Result<String, Error> {
    let trimmed = markdown.trim_start_matches('\u{feff}').trim_start();
    let (fm_opt, body) = super::roundtrip::frontmatter(trimmed)
        .map_or((None, trimmed), |(m, b)| (Some(m), b));
    let fm: Option<StandardsFrontmatter> = fm_opt.and_then(|s| serde_saphyr::from_str(s).ok());

    let docname = fm
        .as_ref()
        .and_then(|f| f.docname.clone())
        .unwrap_or_else(|| "draft-sorane-spec-00".to_owned());
    let title = fm
        .as_ref()
        .and_then(|f| f.title.clone())
        .unwrap_or_else(|| "Untitled Internet-Draft".to_owned());
    let abbrev = fm
        .as_ref()
        .and_then(|f| f.abbrev.clone())
        .unwrap_or_else(|| title.clone());
    let category = fm
        .as_ref()
        .and_then(|f| f.category.clone())
        .unwrap_or_else(|| "std".to_owned());
    let ipr = fm
        .as_ref()
        .and_then(|f| f.ipr.clone())
        .unwrap_or_else(|| "trust200902".to_owned());

    let mut xml = String::with_capacity(markdown.len() * 2);
    xml.push_str("<?xml version=\"1.0\" encoding=\"utf-8\"?>\n");
    xml.push_str(&format!(
        "<rfc xmlns:xi=\"http://www.w3.org/2001/XInclude\" version=\"3\" docName=\"{}\" category=\"{}\" ipr=\"{}\" submissionType=\"IETF\" consensus=\"true\">\n",
        xml_escape(&docname),
        xml_escape(&category),
        xml_escape(&ipr),
    ));
    xml.push_str("  <front>\n");
    xml.push_str(&format!(
        "    <title abbrev=\"{}\">{}</title>\n",
        xml_escape(&abbrev),
        xml_escape(&title)
    ));
    xml.push_str(&format!(
        "    <seriesInfo name=\"Internet-Draft\" value=\"{}\"/>\n",
        xml_escape(&docname)
    ));
    if let Some(ref f) = fm {
        for a in &f.authors {
            let init = a.initials.as_deref().unwrap_or("");
            let sur = a.surname.as_deref().unwrap_or(&a.fullname);
            xml.push_str(&format!(
                "    <author fullname=\"{}\" initials=\"{}\" surname=\"{}\">\n",
                xml_escape(&a.fullname),
                xml_escape(init),
                xml_escape(sur)
            ));
            if let Some(ref org) = a.organization {
                xml.push_str(&format!("      <organization>{}</organization>\n", xml_escape(org)));
            }
            if let Some(ref em) = a.email {
                xml.push_str(&format!("      <address><email>{}</email></address>\n", xml_escape(em)));
            }
            xml.push_str("    </author>\n");
        }
        if let Some(ref date) = f.date {
            let parts: Vec<&str> = date.split('-').collect();
            if parts.len() == 3 {
                xml.push_str(&format!(
                    "    <date year=\"{}\" month=\"{}\" day=\"{}\"/>\n",
                    xml_escape(parts[0]),
                    xml_escape(parts[1]),
                    xml_escape(parts[2])
                ));
            }
        }
        if let Some(ref area) = f.area {
            xml.push_str(&format!("    <area>{}</area>\n", xml_escape(area)));
        }
        if let Some(ref wg) = f.workgroup {
            xml.push_str(&format!("    <workgroup>{}</workgroup>\n", xml_escape(wg)));
        }
    }

    // Collect sections, abstract, and references from body
    let mut abstract_paras: Vec<String> = Vec::new();
    let mut middle_xml = String::new();
    let mut refs: Vec<StandardReference> = Vec::new();
    let mut open_section = false;
    let mut in_abstract = false;
    let mut in_fence = false;
    let mut fence_lang = String::new();
    let mut fence_body = String::new();

    for line in body.lines() {
        let t = line.trim();
        if t.starts_with("```") {
            if !in_fence {
                in_fence = true;
                fence_lang = t
                    .trim_start_matches('`')
                    .split_whitespace()
                    .next()
                    .unwrap_or("")
                    .to_ascii_lowercase();
                fence_body.clear();
            } else {
                match fence_lang.as_str() {
                    "references" | "normative-refs" => {
                        refs.extend(parse_references_block(&fence_body));
                    }
                    "bitfield" | "packet" => {
                        if let Some(ascii) = render_bitfield_ascii_rfc(&fence_body) {
                            middle_xml.push_str("      <artwork type=\"ascii-art\"><![CDATA[\n");
                            middle_xml.push_str(&ascii);
                            middle_xml.push_str("]]></artwork>\n");
                        }
                    }
                    other => {
                        let stype = if other.is_empty() { "text" } else { other };
                        middle_xml.push_str(&format!(
                            "      <sourcecode type=\"{}\"><![CDATA[\n{}]]></sourcecode>\n",
                            xml_escape(stype),
                            fence_body
                        ));
                    }
                }
                in_fence = false;
                fence_lang.clear();
                fence_body.clear();
            }
            continue;
        }
        if in_fence {
            fence_body.push_str(line);
            fence_body.push('\n');
            continue;
        }
        if t.is_empty() {
            continue;
        }
        if t.starts_with("# ") {
            continue; // Document title already in <front>
        }
        if let Some(h2) = t.strip_prefix("## ").or_else(|| t.strip_prefix("### ")) {
            let h_clean = h2.trim();
            if h_clean.eq_ignore_ascii_case("abstract") {
                in_abstract = true;
                continue;
            }
            in_abstract = false;
            if open_section {
                middle_xml.push_str("    </section>\n");
            }
            let anchor: String = h_clean
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' })
                .collect();
            middle_xml.push_str(&format!(
                "    <section anchor=\"{}\">\n      <name>{}</name>\n",
                xml_escape(anchor.trim_matches('-')),
                xml_escape(h_clean)
            ));
            open_section = true;
            continue;
        }
        if in_abstract {
            abstract_paras.push(t.to_owned());
        } else {
            if !open_section {
                middle_xml.push_str("    <section anchor=\"intro\">\n      <name>Introduction</name>\n");
                open_section = true;
            }
            middle_xml.push_str(&format!("      <t>{}</t>\n", tag_bcp14_and_xrefs(t)));
        }
    }
    if open_section {
        middle_xml.push_str("    </section>\n");
    }

    if !abstract_paras.is_empty() {
        xml.push_str("    <abstract>\n");
        for p in abstract_paras {
            xml.push_str(&format!("      <t>{}</t>\n", xml_escape(&p)));
        }
        xml.push_str("    </abstract>\n");
    }
    xml.push_str("  </front>\n");
    xml.push_str("  <middle>\n");
    xml.push_str(&middle_xml);
    xml.push_str("  </middle>\n");

    // Back matter: Normative & Informative References
    let norm: Vec<&StandardReference> = refs
        .iter()
        .filter(|r| !r.kind.eq_ignore_ascii_case("informative"))
        .collect();
    let info: Vec<&StandardReference> = refs
        .iter()
        .filter(|r| r.kind.eq_ignore_ascii_case("informative"))
        .collect();
    if !norm.is_empty() || !info.is_empty() {
        xml.push_str("  <back>\n");
        xml.push_str("    <references>\n      <name>References</name>\n");
        for (sec_name, list) in [("Normative References", norm), ("Informative References", info)] {
            if list.is_empty() {
                continue;
            }
            xml.push_str(&format!("      <references>\n        <name>{sec_name}</name>\n"));
            for r in list {
                let target = r
                    .url
                    .clone()
                    .or_else(|| canonical_standard_url(&r.standard))
                    .unwrap_or_default();
                let target_attr = if target.is_empty() {
                    String::new()
                } else {
                    format!(" target=\"{}\"", xml_escape(&target))
                };
                xml.push_str(&format!(
                    "        <reference anchor=\"{}\"{}>\n          <front>\n            <title>{}</title>\n",
                    xml_escape(&r.id),
                    target_attr,
                    xml_escape(&r.title)
                ));
                if let Some(ref d) = r.date {
                    let year = d.split('-').next().unwrap_or(d);
                    xml.push_str(&format!("            <date year=\"{}\"/>\n", xml_escape(year)));
                }
                xml.push_str("          </front>\n        </reference>\n");
            }
            xml.push_str("      </references>\n");
        }
        xml.push_str("    </references>\n");
        xml.push_str("  </back>\n");
    }
    xml.push_str("</rfc>\n");
    Ok(xml)
}

// ---------------------------------------------------------------------------
// IETF RFC (.txt / xml2rfc v3 .xml) -> soraneDocs Rich Markdown importer
// ---------------------------------------------------------------------------

/// Result of importing an IETF RFC or Internet-Draft (`.txt` or `xml2rfc v3` `.xml`)
/// into soraneDocs Rich Markdown with auto-upgraded `ascii-art` SVG diagrams and
/// structured `references` blocks.
#[derive(Debug, Clone, Serialize)]
pub struct RfcImportResult {
    pub markdown: String,
    pub source_format: String,
    pub title: String,
    pub docname: Option<String>,
    pub diagrams_upgraded: usize,
    pub references_imported: usize,
    pub sections_imported: usize,
}

fn looks_like_ascii_diagram(block: &str) -> bool {
    let lines: Vec<&str> = block.lines().filter(|l| !l.trim().is_empty()).collect();
    if lines.len() < 2 {
        return false;
    }
    let has_box_rule = lines
        .iter()
        .any(|l| l.contains("+---") || l.contains("+-+-") || l.contains("+==="));
    let has_pipe_and_arrow = lines.iter().any(|l| l.contains('|'))
        && lines
            .iter()
            .any(|l| l.contains("-->") || l.contains("<--") || l.contains("---") || l.contains("+-"));
    let has_bit_ruler = lines
        .iter()
        .any(|l| l.contains("0 1 2 3 4 5 6 7") || (l.contains("0") && l.contains("1") && l.contains("2") && l.contains("3") && has_box_rule));
    has_box_rule || has_pipe_and_arrow || has_bit_ruler
}

fn dedent_block(lines: &[&str]) -> String {
    let min_indent = lines
        .iter()
        .filter(|l| !l.trim().is_empty())
        .map(|l| l.bytes().take_while(|&b| b == b' ').count())
        .min()
        .unwrap_or(0);
    lines
        .iter()
        .map(|l| {
            if l.len() >= min_indent && l.as_bytes()[..min_indent].iter().all(|&b| b == b' ') {
                l[min_indent..].trim_end()
            } else {
                l.trim_end()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn convert_rfc_bracket_citations(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len() + 16);
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'[' && (i == 0 || bytes[i - 1] != b'[') {
            if let Some(rel_end) = text[i + 1..].find(']') {
                let candidate = &text[i + 1..i + 1 + rel_end];
                let after = i + 1 + rel_end + 1;
                let followed_by_paren_or_bracket = bytes
                    .get(after)
                    .is_some_and(|&b| b == b'(' || b == b']');
                let is_ref = !followed_by_paren_or_bracket
                    && candidate.len() >= 3
                    && candidate.len() <= 32
                    && (candidate.starts_with("RFC")
                        || candidate.starts_with("BCP")
                        || candidate.starts_with("STD")
                        || candidate.starts_with("ISO")
                        || candidate.starts_with("IEC")
                        || candidate.starts_with("ITU")
                        || candidate.starts_with("I-D."))
                    && candidate
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.' || b == b'_');
                if is_ref {
                    out.push_str("[[");
                    out.push_str(candidate);
                    out.push_str("]]");
                    i = after;
                    continue;
                }
            }
        }
        let ch = text[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn render_xml_inline(node: roxmltree::Node<'_, '_>, out: &mut String) {
    for child in node.children() {
        if child.is_text() {
            if let Some(t) = child.text() {
                out.push_str(t);
            }
        } else if child.is_element() {
            match child.tag_name().name() {
                "bcp14" => {
                    if let Some(t) = child.text() {
                        out.push_str(t.trim());
                    }
                }
                "xref" => {
                    if let Some(target) = child.attribute("target") {
                        out.push_str("[[");
                        out.push_str(target.trim());
                        out.push_str("]]");
                    } else if let Some(t) = child.text() {
                        out.push_str(t);
                    }
                }
                "tt" => {
                    out.push('`');
                    render_xml_inline(child, out);
                    out.push('`');
                }
                "strong" => {
                    out.push_str("**");
                    render_xml_inline(child, out);
                    out.push_str("**");
                }
                "em" => {
                    out.push('*');
                    render_xml_inline(child, out);
                    out.push('*');
                }
                "eref" => {
                    let target = child.attribute("target").unwrap_or("");
                    let mut label = String::new();
                    render_xml_inline(child, &mut label);
                    let label = label.trim();
                    if label.is_empty() {
                        out.push_str(target);
                    } else {
                        out.push_str(&format!("[{label}]({target})"));
                    }
                }
                _ => render_xml_inline(child, out),
            }
        }
    }
}

fn normalize_ws(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn render_xml_section(
    node: roxmltree::Node<'_, '_>,
    depth: usize,
    out: &mut String,
    diagrams_upgraded: &mut usize,
    sections_imported: &mut usize,
) {
    *sections_imported += 1;
    let heading_name = node
        .children()
        .find(|c| c.is_element() && c.tag_name().name() == "name")
        .map(|n| normalize_ws(&n.text().unwrap_or_default()))
        .or_else(|| node.attribute("title").map(normalize_ws))
        .unwrap_or_else(|| "Section".to_owned());
    let hashes = "#".repeat(depth.clamp(1, 6));
    out.push_str(&format!("{hashes} {heading_name}\n\n"));

    for child in node.children().filter(|c| c.is_element()) {
        match child.tag_name().name() {
            "name" => {}
            "t" => {
                let mut para = String::new();
                render_xml_inline(child, &mut para);
                let clean = normalize_ws(&para);
                if !clean.is_empty() {
                    out.push_str(&clean);
                    out.push_str("\n\n");
                }
            }
            "figure" => {
                let caption = child
                    .children()
                    .find(|c| c.is_element() && c.tag_name().name() == "name")
                    .and_then(|n| n.text())
                    .map(normalize_ws);
                for inner in child.children().filter(|c| c.is_element()) {
                    if inner.tag_name().name() == "artwork" || inner.tag_name().name() == "sourcecode" {
                        let raw = inner.text().unwrap_or("").trim_matches('\n');
                        if !raw.trim().is_empty() {
                            if inner.tag_name().name() == "artwork"
                                && (inner.attribute("type") == Some("ascii-art")
                                    || looks_like_ascii_diagram(raw))
                            {
                                *diagrams_upgraded += 1;
                                out.push_str("```ascii-art\n");
                            } else {
                                let lang = inner.attribute("type").unwrap_or("");
                                out.push_str(&format!("```{lang}\n"));
                            }
                            out.push_str(raw);
                            out.push_str("\n```\n\n");
                        }
                    }
                }
                if let Some(cap) = caption.filter(|c| !c.is_empty()) {
                    out.push_str(&format!("*{cap}*\n\n"));
                }
            }
            "artwork" => {
                let raw = child.text().unwrap_or("").trim_matches('\n');
                if !raw.trim().is_empty() {
                    if child.attribute("type") == Some("ascii-art") || looks_like_ascii_diagram(raw) {
                        *diagrams_upgraded += 1;
                        out.push_str("```ascii-art\n");
                    } else {
                        out.push_str("```\n");
                    }
                    out.push_str(raw);
                    out.push_str("\n```\n\n");
                }
            }
            "sourcecode" => {
                let raw = child.text().unwrap_or("").trim_matches('\n');
                let lang = child.attribute("type").unwrap_or("");
                if !raw.trim().is_empty() {
                    out.push_str(&format!("```{lang}\n{raw}\n```\n\n"));
                }
            }
            "dl" => {
                let mut current_term: Option<String> = None;
                for item in child.children().filter(|c| c.is_element()) {
                    match item.tag_name().name() {
                        "dt" => {
                            let mut buf = String::new();
                            render_xml_inline(item, &mut buf);
                            let clean = normalize_ws(&buf);
                            if !clean.is_empty() {
                                current_term = Some(clean);
                            }
                        }
                        "dd" => {
                            let mut buf = String::new();
                            render_xml_inline(item, &mut buf);
                            let clean = normalize_ws(&buf);
                            if let Some(term) = current_term.take() {
                                out.push_str(&format!("- **{term}**: {clean}\n"));
                            } else if !clean.is_empty() {
                                out.push_str(&format!("- {clean}\n"));
                            }
                        }
                        _ => {}
                    }
                }
                if let Some(term) = current_term {
                    out.push_str(&format!("- **{term}**\n"));
                }
                out.push('\n');
            }
            "table" => {
                let caption = child
                    .children()
                    .find(|c| c.is_element() && c.tag_name().name() == "name")
                    .and_then(|n| n.text())
                    .map(normalize_ws);
                let mut header_rows: Vec<Vec<String>> = Vec::new();
                let mut body_rows: Vec<Vec<String>> = Vec::new();
                for part in child.children().filter(|c| c.is_element()) {
                    let pname = part.tag_name().name();
                    if pname == "thead" || pname == "tbody" || pname == "tfoot" {
                        for tr in part
                            .children()
                            .filter(|c| c.is_element() && c.tag_name().name() == "tr")
                        {
                            let mut row = Vec::new();
                            for cell in tr.children().filter(|c| {
                                c.is_element()
                                    && matches!(c.tag_name().name(), "th" | "td")
                            }) {
                                let mut buf = String::new();
                                render_xml_inline(cell, &mut buf);
                                row.push(normalize_ws(&buf).replace('|', "\\|"));
                            }
                            if !row.is_empty() {
                                if pname == "thead" {
                                    header_rows.push(row);
                                } else {
                                    body_rows.push(row);
                                }
                            }
                        }
                    }
                }
                let cols = header_rows
                    .iter()
                    .chain(body_rows.iter())
                    .map(Vec::len)
                    .max()
                    .unwrap_or(0);
                if cols > 0 {
                    let hdr = header_rows
                        .into_iter()
                        .next()
                        .unwrap_or_else(|| (1..=cols).map(|c| format!("Col {c}")).collect());
                    out.push_str(&format!("| {} |\n", hdr.join(" | ")));
                    out.push_str(&format!("| {} |\n", vec!["---"; cols].join(" | ")));
                    for mut r in body_rows {
                        r.resize(cols, String::new());
                        out.push_str(&format!("| {} |\n", r.join(" | ")));
                    }
                    out.push('\n');
                    if let Some(cap) = caption.filter(|c| !c.is_empty()) {
                        out.push_str(&format!("*{cap}*\n\n"));
                    }
                }
            }
            "aside" | "blockquote" => {
                let mut quoted = Vec::new();
                for sub in child.children().filter(|c| c.is_element()) {
                    let mut buf = String::new();
                    render_xml_inline(sub, &mut buf);
                    let clean = normalize_ws(&buf);
                    if !clean.is_empty() {
                        quoted.push(clean);
                    }
                }
                if quoted.is_empty() {
                    let mut buf = String::new();
                    render_xml_inline(child, &mut buf);
                    let clean = normalize_ws(&buf);
                    if !clean.is_empty() {
                        quoted.push(clean);
                    }
                }
                for q in quoted {
                    out.push_str(&format!("> {q}\n"));
                }
                out.push('\n');
            }
            "ul" => {
                for li in child
                    .children()
                    .filter(|c| c.is_element() && c.tag_name().name() == "li")
                {
                    let mut item = String::new();
                    render_xml_inline(li, &mut item);
                    let clean = normalize_ws(&item);
                    if !clean.is_empty() {
                        out.push_str(&format!("- {clean}\n"));
                    }
                }
                out.push('\n');
            }
            "ol" => {
                for (idx, li) in child
                    .children()
                    .filter(|c| c.is_element() && c.tag_name().name() == "li")
                    .enumerate()
                {
                    let mut item = String::new();
                    render_xml_inline(li, &mut item);
                    let clean = normalize_ws(&item);
                    if !clean.is_empty() {
                        out.push_str(&format!("{}. {clean}\n", idx + 1));
                    }
                }
                out.push('\n');
            }
            "section" => {
                render_xml_section(child, depth + 1, out, diagrams_upgraded, sections_imported);
            }
            _ => {}
        }
    }
}

/// Import an IETF `xml2rfc v3` `.xml` file into soraneDocs Rich Markdown.
/// ASCII diagrams and packet headers inside `<artwork>` are automatically upgraded
/// to ```` ```ascii-art ```` fences so soraneDocs renders them as crisp SVG.
pub fn import_ietf_rfc_xml(xml: &str) -> Result<RfcImportResult, Error> {
    let doc = roxmltree::Document::parse(xml)
        .map_err(|e| Error::xml("xml2rfc", e))?;
    let root = doc.root_element();
    if root.tag_name().name() != "rfc" {
        return Err(Error::new(format!(
            "expected <rfc> root element, found <{}>",
            root.tag_name().name()
        )));
    }

    let docname = root.attribute("docName").map(str::to_owned).or_else(|| {
        root.attribute("number")
            .map(|n| format!("rfc{}", n.trim()))
    });

    let front = root
        .children()
        .find(|c| c.is_element() && c.tag_name().name() == "front");
    let title = front
        .and_then(|f| {
            f.children()
                .find(|c| c.is_element() && c.tag_name().name() == "title")
        })
        .and_then(|t| t.text())
        .map(normalize_ws)
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| docname.clone().unwrap_or_else(|| "IETF Specification".to_owned()));

    let authors: Vec<String> = front
        .into_iter()
        .flat_map(|f| f.children())
        .filter(|c| c.is_element() && c.tag_name().name() == "author")
        .filter_map(|a| {
            a.attribute("fullname")
                .or_else(|| a.attribute("surname"))
                .map(str::to_owned)
        })
        .collect();

    let date_str = front
        .and_then(|f| {
            f.children()
                .find(|c| c.is_element() && c.tag_name().name() == "date")
        })
        .and_then(|d| d.attribute("year"))
        .map(str::to_owned);

    let mut md = String::new();
    md.push_str("---\n");
    md.push_str(&format!("title: \"{}\"\n", title.replace('"', "\\\"")));
    md.push_str("standard_body: IETF\n");
    if let Some(ref dn) = docname {
        md.push_str(&format!("docname: {dn}\n"));
    }
    if !authors.is_empty() {
        md.push_str(&format!("author: \"{}\"\n", authors.join(", ").replace('"', "\\\"")));
    }
    if let Some(ref yr) = date_str {
        md.push_str(&format!("date: \"{yr}\"\n"));
    }
    md.push_str("---\n\n");

    // Abstract
    if let Some(abs) = front.and_then(|f| {
        f.children()
            .find(|c| c.is_element() && c.tag_name().name() == "abstract")
    }) {
        let mut abs_paras = Vec::new();
        for t in abs
            .children()
            .filter(|c| c.is_element() && c.tag_name().name() == "t")
        {
            let mut buf = String::new();
            render_xml_inline(t, &mut buf);
            let clean = normalize_ws(&buf);
            if !clean.is_empty() {
                abs_paras.push(clean);
            }
        }
        if !abs_paras.is_empty() {
            md.push_str("## Abstract\n\n");
            for p in abs_paras {
                md.push_str(&p);
                md.push_str("\n\n");
            }
        }
    }

    let mut diagrams_upgraded = 0usize;
    let mut sections_imported = 0usize;

    if let Some(middle) = root
        .children()
        .find(|c| c.is_element() && c.tag_name().name() == "middle")
    {
        for sec in middle
            .children()
            .filter(|c| c.is_element() && c.tag_name().name() == "section")
        {
            render_xml_section(sec, 1, &mut md, &mut diagrams_upgraded, &mut sections_imported);
        }
    }

    // Back references
    let mut collected_refs: Vec<(String, String, String, Option<String>)> = Vec::new();
    if let Some(back) = root
        .children()
        .find(|c| c.is_element() && c.tag_name().name() == "back")
    {
        for node in back.descendants().filter(|n| n.is_element() && n.tag_name().name() == "references") {
            let sec_name = node
                .children()
                .find(|c| c.is_element() && c.tag_name().name() == "name")
                .and_then(|n| n.text())
                .unwrap_or("")
                .to_ascii_lowercase();
            let kind = if sec_name.contains("informative") {
                "informative"
            } else {
                "normative"
            };
            for r in node
                .children()
                .filter(|c| c.is_element() && c.tag_name().name() == "reference")
            {
                let anchor = r.attribute("anchor").unwrap_or("").trim().to_owned();
                if anchor.is_empty() {
                    continue;
                }
                let r_title = r
                    .descendants()
                    .find(|n| n.is_element() && n.tag_name().name() == "title")
                    .and_then(|t| t.text())
                    .map(normalize_ws)
                    .unwrap_or_else(|| anchor.clone());
                let target = r.attribute("target").map(str::to_owned);
                collected_refs.push((anchor, kind.to_owned(), r_title, target));
            }
        }
    }

    let references_imported = collected_refs.len();
    if !collected_refs.is_empty() {
        md.push_str("# References\n\n```references\n");
        for (id, kind, r_title, target) in collected_refs {
            md.push_str(&format!("- id: {id}\n  kind: {kind}\n  title: \"{}\"\n", r_title.replace('"', "\\\"")));
            if let Some(u) = target {
                md.push_str(&format!("  url: {u}\n"));
            }
        }
        md.push_str("```\n\n");
    }

    if let Some(back) = root
        .children()
        .find(|c| c.is_element() && c.tag_name().name() == "back")
    {
        for sec in back
            .children()
            .filter(|c| c.is_element() && c.tag_name().name() == "section")
        {
            render_xml_section(sec, 1, &mut md, &mut diagrams_upgraded, &mut sections_imported);
        }
    }

    Ok(RfcImportResult {
        markdown: md,
        source_format: "xml2rfc".to_owned(),
        title,
        docname,
        diagrams_upgraded,
        references_imported,
        sections_imported,
    })
}

fn is_rfc_page_furniture(line: &str) -> bool {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return false;
    }
    if trimmed.contains("[Page ") && trimmed.ends_with(']') {
        return true;
    }
    if (trimmed.starts_with("RFC ") || trimmed.starts_with("Internet-Draft"))
        && trimmed.contains("  ")
        && trimmed.len() >= 40
    {
        return true;
    }
    false
}

fn parse_rfc_txt_heading(line: &str) -> Option<(usize, String)> {
    if line.starts_with(' ') || line.starts_with('\t') {
        return None;
    }
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.ends_with('.') && trimmed.contains("...") {
        return None;
    }
    if matches!(
        trimmed,
        "Abstract"
            | "Status of This Memo"
            | "Copyright Notice"
            | "Table of Contents"
            | "References"
            | "Normative References"
            | "Informative References"
            | "Security Considerations"
            | "IANA Considerations"
    ) {
        return Some((1, trimmed.to_owned()));
    }
    // Numbered section: "1.  Introduction", "2.1.  Packet Format", "Appendix A.  Examples"
    if let Some(rest) = trimmed.strip_prefix("Appendix ") {
        if rest.contains('.') {
            return Some((1, trimmed.to_owned()));
        }
    }
    let mut parts = trimmed.splitn(2, char::is_whitespace);
    let num = parts.next()?;
    let title = parts.next()?.trim();
    if title.is_empty() || title.contains("...") {
        return None;
    }
    let clean_num = num.trim_end_matches('.');
    if !clean_num.is_empty()
        && clean_num
            .split('.')
            .all(|seg| !seg.is_empty() && seg.bytes().all(|b| b.is_ascii_digit()))
    {
        let depth = clean_num.split('.').count().clamp(1, 6);
        return Some((depth, format!("{num} {title}")));
    }
    None
}

/// Import a classic plain-text IETF RFC (`.txt`) into soraneDocs Rich Markdown.
/// Strips form-feed page headers/footers, upgrades ASCII packet/box diagrams into
/// ```` ```ascii-art ```` fences (rendered as SVG), converts `[RFCxxxx]` to `[[RFCxxxx]]`,
/// and extracts reference entries into a structured ```` ```references ```` block.
pub fn import_ietf_rfc_txt(text: &str) -> RfcImportResult {
    import_ietf_rfc_txt_owned(text)
}

fn import_ietf_rfc_txt_owned(text: &str) -> RfcImportResult {
    let normalized = text.replace("\r\n", "\n").replace('\x0c', "\n");
    let lines: Vec<&str> = normalized
        .lines()
        .filter(|l| !is_rfc_page_furniture(l))
        .collect();

    let mut docname: Option<String> = None;
    let mut title = String::new();
    let mut header_end = 0usize;

    for (idx, line) in lines.iter().enumerate().take(40) {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("Request for Comments:") {
            let num = rest.split_whitespace().next().unwrap_or("").trim();
            if !num.is_empty() {
                docname = Some(format!("rfc{num}"));
            }
        }
        if t.starts_with("draft-") && docname.is_none() {
            docname = Some(t.split_whitespace().next().unwrap_or(t).to_owned());
        }
        if parse_rfc_txt_heading(line).is_some() {
            header_end = idx;
            break;
        }
    }

    // Heuristic: centered non-metadata line in header is the RFC title
    for line in &lines[..header_end.min(lines.len())] {
        let leading = line.bytes().take_while(|&b| b == b' ').count();
        let t = line.trim();
        if leading >= 6
            && !t.is_empty()
            && !t.contains(':')
            && !t.starts_with("draft-")
            && title.is_empty()
        {
            title = t.to_owned();
        }
    }
    if title.is_empty() {
        title = docname
            .clone()
            .unwrap_or_else(|| "IETF RFC Document".to_owned());
    }

    let mut md = String::new();
    md.push_str("---\n");
    md.push_str(&format!("title: \"{}\"\n", title.replace('"', "\\\"")));
    md.push_str("standard_body: IETF\n");
    if let Some(ref dn) = docname {
        md.push_str(&format!("docname: {dn}\n"));
    }
    md.push_str("---\n\n");

    let mut diagrams_upgraded = 0usize;
    let mut sections_imported = 0usize;
    let mut refs: Vec<(String, String, String)> = Vec::new();
    let mut current_ref_kind: Option<&'static str> = None;
    let mut skip_toc = false;

    let mut i = header_end;
    while i < lines.len() {
        let line = lines[i];
        if let Some((depth, heading)) = parse_rfc_txt_heading(line) {
            let lower = heading.to_ascii_lowercase();
            skip_toc = lower.contains("table of contents");
            if lower.contains("normative references") {
                current_ref_kind = Some("normative");
                i += 1;
                continue;
            } else if lower.contains("informative references") {
                current_ref_kind = Some("informative");
                i += 1;
                continue;
            } else if lower == "references" || lower.ends_with(" references") {
                current_ref_kind = Some("normative");
                i += 1;
                continue;
            } else {
                current_ref_kind = None;
            }
            if !skip_toc {
                sections_imported += 1;
                md.push_str(&format!("{} {heading}\n\n", "#".repeat(depth)));
            }
            i += 1;
            continue;
        }
        if skip_toc || line.trim().is_empty() {
            i += 1;
            continue;
        }

        // Collect a contiguous non-empty block (rejoining ASCII diagrams split across page breaks)
        let mut block_lines: Vec<&str> = Vec::new();
        loop {
            while i < lines.len() && !lines[i].trim().is_empty() && parse_rfc_txt_heading(lines[i]).is_none() {
                block_lines.push(lines[i]);
                i += 1;
            }
            if current_ref_kind.is_some() {
                break;
            }
            // Peek past blank lines to see if a diagram continues immediately after a stripped page break
            let mut next = i;
            while next < lines.len() && lines[next].trim().is_empty() {
                next += 1;
            }
            let prev_is_art = block_lines.last().is_some_and(|l| {
                l.contains("+---") || l.contains("+-+-") || l.contains('|')
            });
            let next_is_art = lines.get(next).is_some_and(|l| {
                parse_rfc_txt_heading(l).is_none()
                    && (l.contains("+---") || l.contains("+-+-") || l.contains('|'))
            });
            if prev_is_art && next_is_art && next > i && !block_lines.is_empty() {
                i = next;
                continue;
            }
            break;
        }

        if let Some(kind) = current_ref_kind {
            let joined = normalize_ws(&block_lines.join(" "));
            if let Some(rest) = joined.strip_prefix('[') {
                if let Some((id, desc)) = rest.split_once(']') {
                    let clean_id = id.trim().to_owned();
                    let ref_title = desc
                        .split('"')
                        .nth(1)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| desc.trim())
                        .to_owned();
                    if !clean_id.is_empty() {
                        refs.push((clean_id, kind.to_owned(), ref_title));
                    }
                }
            }
            continue;
        }

        // Separate trailing "Figure N: ..." caption from ASCII diagrams
        let mut figure_caption: Option<String> = None;
        if block_lines.len() >= 3 {
            let last_trimmed = block_lines.last().unwrap().trim();
            if last_trimmed.starts_with("Figure ") && last_trimmed.contains(':') {
                figure_caption = Some(last_trimmed.to_owned());
                block_lines.pop();
            }
        }

        let dedented = dedent_block(&block_lines);
        if looks_like_ascii_diagram(&dedented) {
            diagrams_upgraded += 1;
            md.push_str("```ascii-art\n");
            md.push_str(&dedented);
            md.push_str("\n```\n\n");
            if let Some(cap) = figure_caption {
                md.push_str(&format!("*{cap}*\n\n"));
            }
        } else {
            if let Some(cap) = figure_caption {
                let first_t = block_lines.first().map(|s| s.trim()).unwrap_or("");
                if first_t.is_empty() {
                    md.push_str(&format!("*{cap}*\n\n"));
                    continue;
                }
                let para = convert_rfc_bracket_citations(&normalize_ws(&block_lines.join(" ")));
                if !para.is_empty() {
                    md.push_str(&para);
                    md.push_str("\n\n");
                }
                md.push_str(&format!("*{cap}*\n\n"));
                continue;
            }
            let first_trimmed = block_lines.first().map(|s| s.trim_start()).unwrap_or("");
            let is_bullet = first_trimmed.starts_with("o  ")
                || first_trimmed.starts_with("*  ")
                || first_trimmed.starts_with("-  ");
            if is_bullet {
                let mut joined_bullet = String::new();
                for (bi, bl) in block_lines.iter().enumerate() {
                    let t = bl.trim();
                    if bi == 0 {
                        let body = t
                            .strip_prefix("o  ")
                            .or_else(|| t.strip_prefix("*  "))
                            .or_else(|| t.strip_prefix("-  "))
                            .unwrap_or(t)
                            .trim();
                        joined_bullet.push_str(body);
                    } else {
                        joined_bullet.push(' ');
                        joined_bullet.push_str(t);
                    }
                }
                let item = convert_rfc_bracket_citations(&normalize_ws(&joined_bullet));
                if !item.is_empty() {
                    md.push_str(&format!("- {item}\n\n"));
                }
            } else {
                let para = convert_rfc_bracket_citations(&normalize_ws(&block_lines.join(" ")));
                if !para.is_empty() {
                    md.push_str(&para);
                    md.push_str("\n\n");
                }
            }
        }
    }

    let references_imported = refs.len();
    if !refs.is_empty() {
        md.push_str("# References\n\n```references\n");
        for (id, kind, r_title) in refs {
            md.push_str(&format!(
                "- id: {id}\n  kind: {kind}\n  title: \"{}\"\n",
                r_title.replace('"', "\\\"")
            ));
        }
        md.push_str("```\n");
    }

    RfcImportResult {
        markdown: md,
        source_format: "rfc-txt".to_owned(),
        title,
        docname,
        diagrams_upgraded,
        references_imported,
        sections_imported,
    }
}

/// Auto-detect and import either an `xml2rfc v3` (`.xml`) or classic IETF RFC (`.txt`)
/// into soraneDocs Rich Markdown.
pub fn import_ietf_rfc(input: &str) -> Result<RfcImportResult, Error> {
    let trimmed = input.trim_start_matches('\u{feff}').trim_start();
    if trimmed.starts_with("<?xml") || trimmed.starts_with("<rfc") {
        import_ietf_rfc_xml(trimmed)
    } else {
        Ok(import_ietf_rfc_txt_owned(input))
    }
}
