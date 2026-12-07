// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Organization-wide FAQ dataset maintenance (`sorane-faq/0.1`) for `soraneSites`
//! and government / municipal standard XLSX workflows (e.g. MIC / Digital Agency FAQ XLSX):
//! - 1 FAQ = 1 Markdown (`sorane-faq/0.1` YAML frontmatter + Markdown answer body)
//! - Bidirectional XLSX <-> Vault sync (department-filtered XLSX export + ID-keyed diff import/merge)
//! - `soraneSites` publishing: Schema.org `FAQPage` JSON-LD + search/RAG JSON index + DOCX/PDF handbook
//! - FAQ Linter: missing required fields, duplicate/conflicting questions across departments,
//!   expired entries (`expires_at < today`), and accidental PII in public answers.

use std::collections::{BTreeMap, HashMap};

use ibis_doc_model::sheet_calc::sheet_of_slide;
use serde::{Deserialize, Serialize};

use crate::Error;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FaqRecord {
    pub faq_id: String,
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub sub_category: String,
    pub question: String,
    #[serde(default)]
    pub answer: String,
    #[serde(default)]
    pub synonyms: Vec<String>,
    #[serde(default)]
    pub department: String,
    #[serde(default)]
    pub legal_basis: String,
    #[serde(default)]
    pub effective_from: String,
    #[serde(default)]
    pub expires_at: String,
    #[serde(default = "default_status")]
    pub status: String, // draft | review | approved | archived
    #[serde(default = "default_visibility")]
    pub visibility: String, // public | internal
    #[serde(default)]
    pub updated_at: String,
    #[serde(default)]
    pub related_urls: Vec<String>,
}

fn default_status() -> String {
    "draft".to_owned()
}

fn default_visibility() -> String {
    "public".to_owned()
}

#[derive(Debug, Clone, Deserialize)]
struct FaqFrontmatter {
    #[serde(default)]
    faq_id: Option<String>,
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    category: Option<String>,
    #[serde(default)]
    sub_category: Option<String>,
    #[serde(default)]
    question: Option<String>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    synonyms: Vec<String>,
    #[serde(default)]
    department: Option<String>,
    #[serde(default)]
    legal_basis: Option<String>,
    #[serde(default)]
    effective_from: Option<String>,
    #[serde(default)]
    expires_at: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    visibility: Option<String>,
    #[serde(default)]
    updated_at: Option<String>,
    #[serde(default)]
    related_urls: Vec<String>,
}

/// Parses a `sorane-faq/0.1` Markdown file (YAML frontmatter + optional `# Question` + answer body).
pub fn parse_faq_markdown(markdown: &str) -> Option<FaqRecord> {
    let trimmed = markdown.trim_start_matches('\u{feff}').trim_start();
    let (fm_str, body) = super::roundtrip::frontmatter(trimmed)?;
    let fm: FaqFrontmatter = serde_saphyr::from_str(fm_str).ok()?;
    let faq_id = fm.faq_id.or(fm.id)?.trim().to_owned();
    if faq_id.is_empty() {
        return None;
    }
    let mut question = fm.question.or(fm.title).unwrap_or_default().trim().to_owned();
    let mut answer_lines = Vec::new();
    let mut consumed_h1 = false;
    for line in body.lines() {
        if !consumed_h1 && line.trim_start().starts_with("# ") {
            let h1 = line.trim_start().trim_start_matches("# ").trim();
            if question.is_empty() {
                question = h1.to_owned();
            }
            consumed_h1 = true;
            continue;
        }
        answer_lines.push(line);
    }
    let answer = answer_lines.join("\n").trim().to_owned();
    Some(FaqRecord {
        faq_id,
        category: fm.category.unwrap_or_default().trim().to_owned(),
        sub_category: fm.sub_category.unwrap_or_default().trim().to_owned(),
        question,
        answer,
        synonyms: fm.synonyms,
        department: fm.department.unwrap_or_default().trim().to_owned(),
        legal_basis: fm.legal_basis.unwrap_or_default().trim().to_owned(),
        effective_from: fm.effective_from.unwrap_or_default().trim().to_owned(),
        expires_at: fm.expires_at.unwrap_or_default().trim().to_owned(),
        status: fm.status.unwrap_or_else(default_status).trim().to_owned(),
        visibility: fm
            .visibility
            .unwrap_or_else(default_visibility)
            .trim()
            .to_owned(),
        updated_at: fm.updated_at.unwrap_or_default().trim().to_owned(),
        related_urls: fm.related_urls,
    })
}

/// Serializes a `FaqRecord` to canonical `sorane-faq/0.1` Markdown.
pub fn serialize_faq_markdown(rec: &FaqRecord) -> String {
    let mut out = String::new();
    out.push_str("---\n");
    out.push_str("profile: sorane-faq/0.1\n");
    out.push_str("type: faq\n");
    out.push_str(&format!("faq_id: {:?}\n", rec.faq_id));
    out.push_str(&format!("category: {:?}\n", rec.category));
    if !rec.sub_category.is_empty() {
        out.push_str(&format!("sub_category: {:?}\n", rec.sub_category));
    }
    out.push_str(&format!("question: {:?}\n", rec.question));
    if !rec.synonyms.is_empty() {
        out.push_str("synonyms:\n");
        for s in &rec.synonyms {
            out.push_str(&format!("  - {:?}\n", s));
        }
    }
    out.push_str(&format!("department: {:?}\n", rec.department));
    if !rec.legal_basis.is_empty() {
        out.push_str(&format!("legal_basis: {:?}\n", rec.legal_basis));
    }
    if !rec.effective_from.is_empty() {
        out.push_str(&format!("effective_from: {:?}\n", rec.effective_from));
    }
    if !rec.expires_at.is_empty() {
        out.push_str(&format!("expires_at: {:?}\n", rec.expires_at));
    }
    out.push_str(&format!("status: {:?}\n", rec.status));
    out.push_str(&format!("visibility: {:?}\n", rec.visibility));
    if !rec.updated_at.is_empty() {
        out.push_str(&format!("updated_at: {:?}\n", rec.updated_at));
    }
    if !rec.related_urls.is_empty() {
        out.push_str("related_urls:\n");
        for u in &rec.related_urls {
            out.push_str(&format!("  - {:?}\n", u));
        }
    }
    out.push_str("---\n\n");
    out.push_str("# ");
    out.push_str(&rec.question);
    out.push_str("\n\n");
    out.push_str(&rec.answer);
    if !out.ends_with('\n') {
        out.push('\n');
    }
    out
}

fn md_table_escape(s: &str) -> String {
    s.replace('|', "｜")
        .replace("\r\n", "\\n")
        .replace('\n', "\\n")
}

/// Exports FAQ records (optionally filtered to one department) to a standard municipal FAQ `.xlsx`.
pub fn export_faq_dataset_xlsx(
    records: &[FaqRecord],
    department_filter: Option<&str>,
) -> Result<Vec<u8>, Error> {
    let filtered: Vec<&FaqRecord> = records
        .iter()
        .filter(|r| {
            department_filter
                .map(|d| r.department.trim() == d.trim())
                .unwrap_or(true)
        })
        .collect();

    let mut wb_md = String::from(
        "---\ntype: workbook\n---\n\n# FAQデータセット\n\n\
         | FAQ_ID | 大分類 | 中分類 | 質問 | 回答 | 言い換え質問 | 所管課 | 根拠法令 | 適用開始日 | 有効期限 | ステータス | 公開区分 | 更新日 | 関連URL |\n\
         | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |\n",
    );
    for r in filtered {
        let syns = r.synonyms.join(" ; ");
        let urls = r.related_urls.join(" ; ");
        wb_md.push_str(&format!(
            "| {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} |\n",
            md_table_escape(&r.faq_id),
            md_table_escape(&r.category),
            md_table_escape(&r.sub_category),
            md_table_escape(&r.question),
            md_table_escape(&r.answer),
            md_table_escape(&syns),
            md_table_escape(&r.department),
            md_table_escape(&r.legal_basis),
            md_table_escape(&r.effective_from),
            md_table_escape(&r.expires_at),
            md_table_escape(&r.status),
            md_table_escape(&r.visibility),
            md_table_escape(&r.updated_at),
            md_table_escape(&urls),
        ));
    }
    let opened = super::open_markdown_workbook(wb_md.into_bytes())?;
    opened
        .source
        .save(&opened.presentation, crate::SaveOptions::default())
}

/// Imports a standard municipal / MIC-style FAQ `.xlsx` into structured `FaqRecord` entries,
/// mapping Japanese and English header aliases automatically.
pub fn import_faq_dataset_xlsx(xlsx_bytes: &[u8]) -> Result<Vec<FaqRecord>, Error> {
    let pres = crate::read_xlsx(xlsx_bytes)?;
    let mut records = Vec::new();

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
        // Locate the header row (first row containing both a Question-like and Answer-like column)
        let mut header_row_idx = None;
        let mut col_map: HashMap<&'static str, u32> = HashMap::new();
        for (&r_idx, cols) in &by_row {
            let mut probe: HashMap<&'static str, u32> = HashMap::new();
            for (&c_idx, raw_h) in cols {
                let h = raw_h.trim().to_ascii_lowercase();
                let key = match h.as_str() {
                    "faq_id" | "id" | "番号" | "no" | "no." => Some("faq_id"),
                    "大分類" | "カテゴリ" | "カテゴリー" | "分類" | "category" => Some("category"),
                    "中分類" | "サブカテゴリ" | "sub_category" => Some("sub_category"),
                    "質問" | "質問内容" | "q" | "question" | "問い" => Some("question"),
                    "回答" | "回答内容" | "a" | "answer" | "答え" => Some("answer"),
                    "言い換え質問" | "類義質問" | "synonyms" => Some("synonyms"),
                    "所管課" | "担当課" | "担当部署" | "部署" | "department" => Some("department"),
                    "根拠法令" | "関係法令" | "legal_basis" => Some("legal_basis"),
                    "適用開始日" | "公開開始日" | "effective_from" => Some("effective_from"),
                    "有効期限" | "公開終了日" | "expires_at" => Some("expires_at"),
                    "ステータス" | "状態" | "status" => Some("status"),
                    "公開区分" | "公開範囲" | "visibility" => Some("visibility"),
                    "更新日" | "最終更新日" | "updated_at" => Some("updated_at"),
                    "関連url" | "url" | "参照url" | "related_urls" => Some("related_urls"),
                    _ => None,
                };
                if let Some(k) = key {
                    probe.entry(k).or_insert(c_idx);
                }
            }
            if probe.contains_key("question") && probe.contains_key("answer") {
                header_row_idx = Some(r_idx);
                col_map = probe;
                break;
            }
        }
        let Some(h_row) = header_row_idx else {
            continue;
        };

        let mut auto_seq = 1usize;
        for (&r_idx, cols) in by_row.range((h_row + 1)..) {
            let get = |k: &str| {
                col_map
                    .get(k)
                    .and_then(|c| cols.get(c))
                    .cloned()
                    .unwrap_or_default()
            };
            let question = get("question");
            let answer = get("answer").replace("\\n", "\n");
            if question.is_empty() && answer.is_empty() {
                continue;
            }
            let mut faq_id = get("faq_id");
            if faq_id.is_empty() {
                faq_id = format!("FAQ-{:03}", auto_seq);
            }
            auto_seq += 1;
            let split_list = |s: String| -> Vec<String> {
                s.split([';', '；', '\n'])
                    .map(|p| p.trim().to_owned())
                    .filter(|p| !p.is_empty())
                    .collect()
            };
            let status_raw = get("status");
            let visibility_raw = get("visibility");
            records.push(FaqRecord {
                faq_id,
                category: get("category"),
                sub_category: get("sub_category"),
                question,
                answer,
                synonyms: split_list(get("synonyms")),
                department: get("department"),
                legal_basis: get("legal_basis"),
                effective_from: get("effective_from"),
                expires_at: get("expires_at"),
                status: if status_raw.is_empty() {
                    default_status()
                } else {
                    status_raw
                },
                visibility: if visibility_raw.is_empty() {
                    default_visibility()
                } else {
                    visibility_raw
                },
                updated_at: get("updated_at"),
                related_urls: split_list(get("related_urls")),
            });
            let _ = r_idx;
        }
    }

    Ok(records)
}

#[derive(Debug, Clone, Serialize)]
pub struct FaqMergeReport {
    pub merged: Vec<FaqRecord>,
    pub added_ids: Vec<String>,
    pub updated_ids: Vec<String>,
    pub unchanged_ids: Vec<String>,
}

/// ID-keyed merge of incoming department XLSX edits into the organization-wide Vault FAQ set.
pub fn merge_faq_records(existing: &[FaqRecord], incoming: &[FaqRecord]) -> FaqMergeReport {
    let mut map: BTreeMap<String, FaqRecord> = existing
        .iter()
        .map(|r| (r.faq_id.clone(), r.clone()))
        .collect();
    let mut added_ids = Vec::new();
    let mut updated_ids = Vec::new();
    let mut unchanged_ids = Vec::new();

    for inc in incoming {
        match map.get(&inc.faq_id) {
            None => {
                added_ids.push(inc.faq_id.clone());
                map.insert(inc.faq_id.clone(), inc.clone());
            }
            Some(prev) if prev == inc => {
                unchanged_ids.push(inc.faq_id.clone());
            }
            Some(_) => {
                updated_ids.push(inc.faq_id.clone());
                map.insert(inc.faq_id.clone(), inc.clone());
            }
        }
    }

    FaqMergeReport {
        merged: map.into_values().collect(),
        added_ids,
        updated_ids,
        unchanged_ids,
    }
}

/// Publishes approved public FAQ records as Schema.org `FAQPage` JSON-LD for `soraneSites` SEO & RAG.
pub fn export_faq_schema_org_jsonld(records: &[FaqRecord], site_url: &str) -> String {
    let entities: Vec<serde_json::Value> = records
        .iter()
        .filter(|r| {
            r.status.eq_ignore_ascii_case("approved")
                && r.visibility.eq_ignore_ascii_case("public")
        })
        .map(|r| {
            serde_json::json!({
                "@type": "Question",
                "identifier": r.faq_id,
                "name": r.question,
                "alternateName": r.synonyms,
                "acceptedAnswer": {
                    "@type": "Answer",
                    "text": r.answer,
                    "dateModified": r.updated_at,
                }
            })
        })
        .collect();
    let doc = serde_json::json!({
        "@context": "https://schema.org",
        "@type": "FAQPage",
        "url": site_url,
        "mainEntity": entities,
    });
    serde_json::to_string_pretty(&doc).unwrap_or_else(|_| "{}".to_owned())
}

/// Publishes approved public FAQ records as a compact `soraneSites` search & chatbot JSON index.
pub fn export_faq_search_index_json(records: &[FaqRecord]) -> String {
    let items: Vec<&FaqRecord> = records
        .iter()
        .filter(|r| {
            r.status.eq_ignore_ascii_case("approved")
                && r.visibility.eq_ignore_ascii_case("public")
        })
        .collect();
    serde_json::to_string_pretty(&items).unwrap_or_else(|_| "[]".to_owned())
}

/// Synthesizes a categorized Markdown handbook (for printable DOCX / PDF distribution).
pub fn export_faq_handbook_markdown(records: &[FaqRecord], title: &str) -> String {
    let mut by_cat: BTreeMap<String, Vec<&FaqRecord>> = BTreeMap::new();
    for r in records
        .iter()
        .filter(|r| r.status.eq_ignore_ascii_case("approved"))
    {
        let cat = if r.category.is_empty() {
            "その他".to_owned()
        } else {
            r.category.clone()
        };
        by_cat.entry(cat).or_default().push(r);
    }

    let mut out = format!("# {title}\n\n");
    for (cat, list) in by_cat {
        out.push_str(&format!("## {cat}\n\n"));
        for r in list {
            out.push_str(&format!("### [{}] {}\n\n", r.faq_id, r.question));
            out.push_str(&r.answer);
            out.push_str("\n\n");
            let mut meta = Vec::new();
            if !r.department.is_empty() {
                meta.push(format!("所管課: {}", r.department));
            }
            if !r.legal_basis.is_empty() {
                meta.push(format!("根拠法令: {}", r.legal_basis));
            }
            if !r.updated_at.is_empty() {
                meta.push(format!("更新日: {}", r.updated_at));
            }
            if !meta.is_empty() {
                out.push_str(&format!("> {}\n\n", meta.join(" / ")));
            }
        }
    }
    out
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct FaqLintIssue {
    pub severity: &'static str, // "error" | "warning"
    pub kind: &'static str,
    pub faq_id: String,
    pub message: String,
}

fn normalize_question(q: &str) -> String {
    q.chars()
        .filter(|c| !c.is_whitespace() && !matches!(c, '?' | '？' | '。' | '、' | '「' | '」'))
        .flat_map(|c| c.to_lowercase())
        .collect()
}

fn has_possible_pii(text: &str) -> bool {
    // Detect personal email addresses or 12-digit MyNumber-like sequences in public FAQ text
    if text.contains('@') && text.split_whitespace().any(|w| w.contains('@') && w.contains('.')) {
        return true;
    }
    let mut digit_run = 0usize;
    for ch in text.chars() {
        if ch.is_ascii_digit() {
            digit_run += 1;
            if digit_run == 12 {
                return true;
            }
        } else if ch != '-' {
            digit_run = 0;
        }
    }
    false
}

/// Lints an organization-wide FAQ dataset for missing required metadata, duplicate IDs/questions,
/// expired approved records (`expires_at < today_iso`), and potential PII in public answers.
pub fn lint_faq_dataset(records: &[FaqRecord], today_iso: &str) -> Vec<FaqLintIssue> {
    let mut issues = Vec::new();
    let mut seen_ids: HashMap<&str, usize> = HashMap::new();
    let mut seen_questions: HashMap<String, (&str, &str)> = HashMap::new();

    for rec in records {
        if let Some(prev) = seen_ids.insert(rec.faq_id.as_str(), 1) {
            let _ = prev;
            issues.push(FaqLintIssue {
                severity: "error",
                kind: "duplicate_faq_id",
                faq_id: rec.faq_id.clone(),
                message: format!("FAQ ID `{}` が重複しています。", rec.faq_id),
            });
        }
        if rec.question.trim().is_empty() || rec.answer.trim().is_empty() {
            issues.push(FaqLintIssue {
                severity: "error",
                kind: "missing_content",
                faq_id: rec.faq_id.clone(),
                message: "質問または回答が空です。".to_owned(),
            });
        }
        if rec.department.trim().is_empty() || rec.category.trim().is_empty() {
            issues.push(FaqLintIssue {
                severity: "warning",
                kind: "missing_metadata",
                faq_id: rec.faq_id.clone(),
                message: "所管課または大分類が未設定です。".to_owned(),
            });
        }
        let norm_q = normalize_question(&rec.question);
        if !norm_q.is_empty() {
            if let Some(&(other_id, other_dept)) = seen_questions.get(&norm_q) {
                issues.push(FaqLintIssue {
                    severity: "warning",
                    kind: "duplicate_question",
                    faq_id: rec.faq_id.clone(),
                    message: format!(
                        "`{other_id}`（{other_dept}）と同一または酷似した質問が重複しています。"
                    ),
                });
            } else {
                seen_questions.insert(norm_q, (rec.faq_id.as_str(), rec.department.as_str()));
            }
        }
        if !rec.expires_at.is_empty()
            && !today_iso.is_empty()
            && rec.status.eq_ignore_ascii_case("approved")
            && rec.expires_at.as_str() < today_iso
        {
            issues.push(FaqLintIssue {
                severity: "warning",
                kind: "expired_faq",
                faq_id: rec.faq_id.clone(),
                message: format!(
                    "有効期限（{}）を過ぎた公開済み FAQ です（基準日: {today_iso}）。",
                    rec.expires_at
                ),
            });
        }
        if rec.visibility.eq_ignore_ascii_case("public") && has_possible_pii(&rec.answer) {
            issues.push(FaqLintIssue {
                severity: "error",
                kind: "possible_pii_in_public_faq",
                faq_id: rec.faq_id.clone(),
                message: "公開用 FAQ 回答に個人情報（メールアドレスまたは12桁番号等）が含まれている可能性があります。".to_owned(),
            });
        }
    }

    issues
}
