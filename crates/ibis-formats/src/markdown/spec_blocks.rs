// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Software specification & technical design blocks for DOCX (`FlowDocument`) rendering
//! plus structured specification diagnostics (`spec_diagnose`):
//! - `ui-spec` / `screen-spec`: structured screen item definition + events/transitions
//!   (pairs cleanly with `browser html annotate=true` via `data-spec-id`)
//! - `rev-history` / `revision-history`: document revision log & approval sign-off table
//! - `raci`: responsibility assignment matrix
//! - `slo` / `sla`: service level objectives & error budgets
//! - `stride` / `threat-model`: security threat model table
//! - DOCX native table rendering for `adr`, `roadmap`/`gantt`, `incident`/`postmortem`,
//!   `api`/`http`, `arch`/`c4`, and `tree`/`filetree` so one Markdown spec renders cleanly
//!   in both DOCX specifications and PPTX review decks.

use std::collections::{BTreeMap, BTreeSet};

use ibis_doc_model::FlowAlign;
use serde::{Deserialize, Serialize};

/// Parsed native table representation ready for `build_table_block` in `markdown.rs`.
#[derive(Debug, Clone)]
pub(super) struct SpecTable {
    pub headers: Vec<String>,
    pub alignments: Vec<Option<FlowAlign>>,
    pub rows: Vec<Vec<String>>,
}

/// Returns true if `lang` is a structured specification or technical block handled natively in DOCX.
pub(super) fn is_docx_spec_table_block(lang: &str) -> bool {
    matches!(
        lang,
        "ui-spec"
            | "screen-spec"
            | "rev-history"
            | "revision-history"
            | "raci"
            | "slo"
            | "sla"
            | "stride"
            | "threat-model"
            | "adr"
            | "roadmap"
            | "gantt"
            | "incident"
            | "postmortem"
            | "api"
            | "http"
            | "arch"
            | "c4"
            | "tree"
            | "filetree"
    )
}

/// Fences that the slide auto layout renders natively (diagrams, timelines, trees) from the
/// raw code paragraph. In a slide chunk they must stay code blocks instead of DOCX tables.
pub(super) fn is_slide_native_tech_block(lang: &str) -> bool {
    matches!(
        lang,
        "adr"
            | "roadmap"
            | "gantt"
            | "incident"
            | "postmortem"
            | "api"
            | "http"
            | "arch"
            | "c4"
            | "tree"
            | "filetree"
    )
}

/// Converts a structured specification / tech-design fence into a native DOCX `SpecTable`.
pub(super) fn render_docx_spec_table(lang: &str, content: &str) -> Option<SpecTable> {
    match lang {
        "ui-spec" | "screen-spec" => render_ui_spec(content),
        "rev-history" | "revision-history" => render_rev_history(content),
        "raci" => render_raci(content),
        "slo" | "sla" => render_slo(content),
        "stride" | "threat-model" => render_stride(content),
        "adr" => render_adr_docx(content),
        "roadmap" | "gantt" => render_roadmap_docx(content),
        "incident" | "postmortem" => render_incident_docx(content),
        "api" | "http" => render_api_docx(content),
        "arch" | "c4" => render_arch_docx(content),
        "tree" | "filetree" => render_tree_docx(content),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// 1. ui-spec / screen-spec
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct UiSpec {
    #[serde(default)]
    pub screen_id: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub route: Option<String>,
    #[serde(default)]
    pub roles: Vec<String>,
    #[serde(default)]
    pub items: Vec<UiSpecItem>,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct UiSpecItem {
    pub id: String,
    pub label: String,
    #[serde(rename = "type", default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub max_length: Option<u32>,
    #[serde(default)]
    pub validation: Option<String>,
    #[serde(default)]
    pub bind: Option<String>,
    #[serde(default)]
    pub action: Option<String>,
    #[serde(default)]
    pub next: Option<String>,
    #[serde(default)]
    pub req: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
}

fn render_ui_spec(content: &str) -> Option<SpecTable> {
    let spec: UiSpec = serde_saphyr::from_str(content).ok()?;
    if spec.items.is_empty() {
        return None;
    }
    let mut rows = Vec::new();
    // Optional metadata summary row at top
    let mut meta_parts = Vec::new();
    if let Some(ref sid) = spec.screen_id {
        meta_parts.push(format!("**{sid}**"));
    }
    if let Some(ref title) = spec.title {
        meta_parts.push(title.clone());
    }
    if let Some(ref route) = spec.route {
        meta_parts.push(format!("`{route}`"));
    }
    if !spec.roles.is_empty() {
        meta_parts.push(format!("権限: {}", spec.roles.join(", ")));
    }
    if !meta_parts.is_empty() {
        rows.push(vec![
            "**画面概要**".to_owned(),
            meta_parts.join(" / "),
            "—".to_owned(),
            "—".to_owned(),
            "—".to_owned(),
            "—".to_owned(),
        ]);
    }

    for item in &spec.items {
        let mut rules = Vec::new();
        if let Some(ml) = item.max_length {
            rules.push(format!("最大{ml}文字"));
        }
        if let Some(ref v) = item.validation {
            rules.push(v.clone());
        }
        if let Some(ref n) = item.note {
            rules.push(n.clone());
        }
        let mut links = Vec::new();
        if let Some(ref b) = item.bind {
            links.push(format!("bind: `{b}`"));
        }
        if let Some(ref a) = item.action {
            links.push(format!("action: `{a}`"));
        }
        if let Some(ref nx) = item.next {
            links.push(format!("→ `{nx}`"));
        }
        if let Some(ref rq) = item.req {
            links.push(format!("[{rq}]"));
        }
        rows.push(vec![
            format!("`{}`", item.id),
            item.label.clone(),
            item.kind.clone().unwrap_or_else(|| "text".to_owned()),
            if item.required { "必須".to_owned() } else { "任意".to_owned() },
            if rules.is_empty() { "—".to_owned() } else { rules.join(" / ") },
            if links.is_empty() { "—".to_owned() } else { links.join(" / ") },
        ]);
    }

    Some(SpecTable {
        headers: vec![
            "ID".to_owned(),
            "項目名".to_owned(),
            "種別".to_owned(),
            "必須".to_owned(),
            "制約・検証".to_owned(),
            "連携・遷移・要件".to_owned(),
        ],
        alignments: vec![
            Some(FlowAlign::Left),
            Some(FlowAlign::Left),
            Some(FlowAlign::Center),
            Some(FlowAlign::Center),
            Some(FlowAlign::Left),
            Some(FlowAlign::Left),
        ],
        rows,
    })
}

// ---------------------------------------------------------------------------
// 2. rev-history / revision-history
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize)]
struct RevHistorySpec {
    #[serde(default)]
    revisions: Vec<RevEntry>,
    #[serde(default)]
    approvals: Option<ApprovalBlock>,
}

#[derive(Debug, Clone, Deserialize)]
struct RevEntry {
    version: String,
    #[serde(default)]
    date: String,
    #[serde(default)]
    author: String,
    #[serde(default)]
    summary: String,
    #[serde(default)]
    approver: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct ApprovalBlock {
    #[serde(default)]
    prepared: Option<String>,
    #[serde(default)]
    reviewed: Option<String>,
    #[serde(default)]
    approved: Option<String>,
}

fn render_rev_history(content: &str) -> Option<SpecTable> {
    let spec: RevHistorySpec = serde_saphyr::from_str(content).ok()?;
    if spec.revisions.is_empty() && spec.approvals.is_none() {
        return None;
    }
    let mut rows: Vec<Vec<String>> = spec
        .revisions
        .into_iter()
        .map(|r| {
            vec![
                format!("**{}**", r.version),
                r.date,
                r.author,
                r.summary,
                r.approver.unwrap_or_else(|| "—".to_owned()),
            ]
        })
        .collect();
    if let Some(ap) = spec.approvals {
        let line = [
            ap.prepared.map(|v| format!("作成: {v}")),
            ap.reviewed.map(|v| format!("確認: {v}")),
            ap.approved.map(|v| format!("承認: {v}")),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" / ");
        if !line.is_empty() {
            rows.push(vec![
                "**承認欄**".to_owned(),
                "—".to_owned(),
                "—".to_owned(),
                line,
                "押印／署名".to_owned(),
            ]);
        }
    }
    Some(SpecTable {
        headers: vec![
            "版数".to_owned(),
            "日付".to_owned(),
            "作成者".to_owned(),
            "変更内容".to_owned(),
            "承認者".to_owned(),
        ],
        alignments: vec![
            Some(FlowAlign::Center),
            Some(FlowAlign::Center),
            Some(FlowAlign::Left),
            Some(FlowAlign::Left),
            Some(FlowAlign::Left),
        ],
        rows,
    })
}

// ---------------------------------------------------------------------------
// 3. raci
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize)]
struct RaciSpec {
    #[serde(default)]
    roles: Vec<String>,
    #[serde(default)]
    tasks: Vec<RaciTask>,
}

#[derive(Debug, Clone, Deserialize)]
struct RaciTask {
    name: String,
    #[serde(default)]
    assignments: BTreeMap<String, String>,
}

fn render_raci(content: &str) -> Option<SpecTable> {
    let spec: RaciSpec = serde_saphyr::from_str(content).ok()?;
    if spec.roles.is_empty() || spec.tasks.is_empty() {
        return None;
    }
    let mut headers = vec!["業務・タスク".to_owned()];
    headers.extend(spec.roles.iter().cloned());
    let mut alignments = vec![Some(FlowAlign::Left)];
    alignments.extend(spec.roles.iter().map(|_| Some(FlowAlign::Center)));
    let rows = spec
        .tasks
        .into_iter()
        .map(|t| {
            let mut r = vec![t.name];
            for role in &spec.roles {
                let code = t
                    .assignments
                    .get(role)
                    .map(|s| s.trim().to_ascii_uppercase())
                    .unwrap_or_else(|| "—".to_owned());
                r.push(if code == "A" || code == "R" {
                    format!("**{code}**")
                } else {
                    code
                });
            }
            r
        })
        .collect();
    Some(SpecTable {
        headers,
        alignments,
        rows,
    })
}

// ---------------------------------------------------------------------------
// 4. slo / sla
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize)]
struct SloSpec {
    #[serde(default)]
    service: Option<String>,
    #[serde(default)]
    window: Option<String>,
    #[serde(default)]
    objectives: Vec<SloObjective>,
}

#[derive(Debug, Clone, Deserialize)]
struct SloObjective {
    name: String,
    #[serde(default)]
    indicator: String,
    target: String,
    #[serde(default)]
    budget: Option<String>,
    #[serde(default)]
    alert: Option<String>,
}

fn render_slo(content: &str) -> Option<SpecTable> {
    let spec: SloSpec = serde_saphyr::from_str(content).ok()?;
    if spec.objectives.is_empty() {
        return None;
    }
    let mut rows = Vec::new();
    if spec.service.is_some() || spec.window.is_some() {
        rows.push(vec![
            format!("**{}**", spec.service.as_deref().unwrap_or("対象サービス")),
            format!("評価窓: {}", spec.window.as_deref().unwrap_or("30d")),
            "—".to_owned(),
            "—".to_owned(),
            "—".to_owned(),
        ]);
    }
    for obj in spec.objectives {
        rows.push(vec![
            obj.name,
            obj.indicator,
            format!("**{}**", obj.target),
            obj.budget.unwrap_or_else(|| "—".to_owned()),
            obj.alert.unwrap_or_else(|| "—".to_owned()),
        ]);
    }
    Some(SpecTable {
        headers: vec![
            "SLO 項目".to_owned(),
            "計測指標 (SLI)".to_owned(),
            "目標値".to_owned(),
            "エラーバジェット".to_owned(),
            "アラート条件".to_owned(),
        ],
        alignments: vec![
            Some(FlowAlign::Left),
            Some(FlowAlign::Left),
            Some(FlowAlign::Center),
            Some(FlowAlign::Center),
            Some(FlowAlign::Left),
        ],
        rows,
    })
}

// ---------------------------------------------------------------------------
// 5. stride / threat-model
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize)]
struct StrideSpec {
    #[serde(default)]
    component: Option<String>,
    #[serde(default)]
    threats: Vec<StrideThreat>,
}

#[derive(Debug, Clone, Deserialize)]
struct StrideThreat {
    category: String,
    threat: String,
    #[serde(default)]
    severity: Option<String>,
    #[serde(default)]
    mitigation: String,
    #[serde(default)]
    status: Option<String>,
}

fn render_stride(content: &str) -> Option<SpecTable> {
    let spec: StrideSpec = serde_saphyr::from_str(content).ok()?;
    if spec.threats.is_empty() {
        return None;
    }
    let mut rows = Vec::new();
    if let Some(ref comp) = spec.component {
        rows.push(vec![
            "**対象**".to_owned(),
            comp.clone(),
            "—".to_owned(),
            "—".to_owned(),
            "—".to_owned(),
        ]);
    }
    for t in spec.threats {
        rows.push(vec![
            format!("**{}**", t.category),
            t.threat,
            t.severity.unwrap_or_else(|| "Medium".to_owned()),
            t.mitigation,
            t.status.unwrap_or_else(|| "Open".to_owned()),
        ]);
    }
    Some(SpecTable {
        headers: vec![
            "STRIDE".to_owned(),
            "脅威シナリオ".to_owned(),
            "重大度".to_owned(),
            "緩和策・統制".to_owned(),
            "状態".to_owned(),
        ],
        alignments: vec![
            Some(FlowAlign::Center),
            Some(FlowAlign::Left),
            Some(FlowAlign::Center),
            Some(FlowAlign::Left),
            Some(FlowAlign::Center),
        ],
        rows,
    })
}

// ---------------------------------------------------------------------------
// 6. DOCX native rendering for slide tech blocks (adr, roadmap, incident, api, arch, tree)
// ---------------------------------------------------------------------------

fn render_adr_docx(content: &str) -> Option<SpecTable> {
    let val: serde_json::Value = serde_saphyr::from_str(content).ok()?;
    let title = val.get("title").and_then(|v| v.as_str()).unwrap_or("ADR");
    let id = val.get("id").and_then(|v| v.as_str()).unwrap_or("ADR");
    let status = val.get("status").and_then(|v| v.as_str()).unwrap_or("PROPOSED");
    let mut rows = vec![
        vec!["**ID / 状態**".to_owned(), format!("`{id}` — **{status}**")],
        vec!["**タイトル**".to_owned(), title.to_owned()],
    ];
    for (k, label) in [
        ("context", "背景 (Context)"),
        ("decision", "決定事項 (Decision)"),
        ("consequences", "帰結 (Consequences)"),
    ] {
        if let Some(s) = val.get(k).and_then(|v| v.as_str()) {
            rows.push(vec![format!("**{label}**"), s.to_owned()]);
        }
    }
    if let Some(opts) = val.get("options").and_then(|v| v.as_array()) {
        for opt in opts {
            let name = opt.get("name").and_then(|v| v.as_str()).unwrap_or("Option");
            let chosen = opt.get("chosen").and_then(|v| v.as_bool()).unwrap_or(false);
            let pros = opt.get("pros").and_then(|v| v.as_str()).unwrap_or("");
            let cons = opt.get("cons").and_then(|v| v.as_str()).unwrap_or("");
            let mark = if chosen { "★ 採用: " } else { "" };
            rows.push(vec![
                format!("選択肢: {mark}**{name}**"),
                format!("利点: {pros} / 課題: {cons}"),
            ]);
        }
    }
    Some(SpecTable {
        headers: vec!["項目".to_owned(), "内容".to_owned()],
        alignments: vec![Some(FlowAlign::Left), Some(FlowAlign::Left)],
        rows,
    })
}

fn render_roadmap_docx(content: &str) -> Option<SpecTable> {
    let val: serde_json::Value = serde_saphyr::from_str(content).ok()?;
    let lanes = val.get("lanes").and_then(|v| v.as_array())?;
    let mut rows = Vec::new();
    for lane in lanes {
        let lname = lane.get("name").and_then(|v| v.as_str()).unwrap_or("Lane");
        if let Some(items) = lane.get("items").and_then(|v| v.as_array()) {
            for it in items {
                let title = it.get("title").and_then(|v| v.as_str()).unwrap_or("");
                let start = it.get("start").and_then(|v| v.as_str()).unwrap_or("");
                let end = it.get("end").and_then(|v| v.as_str()).unwrap_or(start);
                let status = it.get("status").and_then(|v| v.as_str()).unwrap_or("planned");
                let owner = it.get("owner").and_then(|v| v.as_str()).unwrap_or("—");
                rows.push(vec![
                    lname.to_owned(),
                    title.to_owned(),
                    format!("{start} – {end}"),
                    status.to_owned(),
                    owner.to_owned(),
                ]);
            }
        }
    }
    if let Some(ms) = val.get("milestones").and_then(|v| v.as_array()) {
        for m in ms {
            let period = m.get("period").and_then(|v| v.as_str()).unwrap_or("");
            let label = m.get("label").and_then(|v| v.as_str()).unwrap_or("");
            rows.push(vec![
                "**Milestone**".to_owned(),
                format!("◆ {label}"),
                period.to_owned(),
                "milestone".to_owned(),
                "—".to_owned(),
            ]);
        }
    }
    if rows.is_empty() {
        return None;
    }
    Some(SpecTable {
        headers: vec![
            "トラック".to_owned(),
            "施策・マイルストーン".to_owned(),
            "期間".to_owned(),
            "状態".to_owned(),
            "担当".to_owned(),
        ],
        alignments: vec![
            Some(FlowAlign::Left),
            Some(FlowAlign::Left),
            Some(FlowAlign::Center),
            Some(FlowAlign::Center),
            Some(FlowAlign::Left),
        ],
        rows,
    })
}

fn render_incident_docx(content: &str) -> Option<SpecTable> {
    let val: serde_json::Value = serde_saphyr::from_str(content).ok()?;
    let id = val.get("id").and_then(|v| v.as_str()).unwrap_or("INC");
    let title = val.get("title").and_then(|v| v.as_str()).unwrap_or("Incident");
    let severity = val.get("severity").and_then(|v| v.as_str()).unwrap_or("SEV-2");
    let mut rows = vec![vec![
        format!("**{id}** ({severity})"),
        title.to_owned(),
    ]];
    if let Some(metrics) = val.get("metrics").and_then(|v| v.as_array()) {
        let m_str = metrics
            .iter()
            .filter_map(|m| {
                Some(format!(
                    "{}: **{}**",
                    m.get("label")?.as_str()?,
                    m.get("value")?.as_str()?
                ))
            })
            .collect::<Vec<_>>()
            .join(" / ");
        if !m_str.is_empty() {
            rows.push(vec!["**メトリクス**".to_owned(), m_str]);
        }
    }
    if let Some(tl) = val.get("timeline").and_then(|v| v.as_array()) {
        for ev in tl {
            let time = ev.get("time").and_then(|v| v.as_str()).unwrap_or("");
            let tag = ev.get("tag").and_then(|v| v.as_str()).unwrap_or("");
            let text = ev.get("text").and_then(|v| v.as_str()).unwrap_or("");
            rows.push(vec![format!("`{time}` [{tag}]"), text.to_owned()]);
        }
    }
    if let Some(act) = val.get("action").and_then(|v| v.as_str()) {
        rows.push(vec!["**再発防止策**".to_owned(), act.to_owned()]);
    }
    Some(SpecTable {
        headers: vec!["区分・時刻".to_owned(), "インシデント詳細".to_owned()],
        alignments: vec![Some(FlowAlign::Left), Some(FlowAlign::Left)],
        rows,
    })
}

fn render_api_docx(content: &str) -> Option<SpecTable> {
    let val: serde_json::Value = serde_saphyr::from_str(content).ok()?;
    let method = val.get("method").and_then(|v| v.as_str()).unwrap_or("GET");
    let path = val.get("path").and_then(|v| v.as_str())?;
    let status = val
        .get("status")
        .map(|v| v.to_string().trim_matches('"').to_owned())
        .unwrap_or_else(|| "200 OK".to_owned());
    let mut rows = vec![vec![
        format!("**{method}** `{path}`"),
        format!("Status: `{status}`"),
    ]];
    if let Some(sum) = val.get("summary").and_then(|v| v.as_str()) {
        rows.push(vec!["**概要**".to_owned(), sum.to_owned()]);
    }
    if let Some(req) = val.get("request") {
        let s = req
            .as_str()
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| req.to_string());
        rows.push(vec!["**Request**".to_owned(), format!("`{s}`")]);
    }
    if let Some(res) = val.get("response") {
        let s = res
            .as_str()
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| res.to_string());
        rows.push(vec!["**Response**".to_owned(), format!("`{s}`")]);
    }
    Some(SpecTable {
        headers: vec!["API 項目".to_owned(), "仕様".to_owned()],
        alignments: vec![Some(FlowAlign::Left), Some(FlowAlign::Left)],
        rows,
    })
}

fn render_arch_docx(content: &str) -> Option<SpecTable> {
    let val: serde_json::Value = serde_saphyr::from_str(content).ok()?;
    let zones = val.get("zones").and_then(|v| v.as_array())?;
    let mut rows = Vec::new();
    for z in zones {
        let zlabel = z.get("label").and_then(|v| v.as_str()).unwrap_or("Zone");
        if let Some(nodes) = z.get("nodes").and_then(|v| v.as_array()) {
            for n in nodes {
                let id = n.get("id").and_then(|v| v.as_str()).unwrap_or("");
                let label = n.get("label").and_then(|v| v.as_str()).unwrap_or(id);
                let sub = n.get("sub").and_then(|v| v.as_str()).unwrap_or("—");
                let icon = n.get("icon").and_then(|v| v.as_str()).unwrap_or("service");
                rows.push(vec![
                    zlabel.to_owned(),
                    format!("`{id}` **{label}**"),
                    format!("`{icon}`"),
                    sub.to_owned(),
                ]);
            }
        }
    }
    if rows.is_empty() {
        return None;
    }
    Some(SpecTable {
        headers: vec![
            "ゾーン".to_owned(),
            "コンポーネント".to_owned(),
            "種別 / CSP".to_owned(),
            "補足".to_owned(),
        ],
        alignments: vec![
            Some(FlowAlign::Left),
            Some(FlowAlign::Left),
            Some(FlowAlign::Center),
            Some(FlowAlign::Left),
        ],
        rows,
    })
}

fn render_tree_docx(content: &str) -> Option<SpecTable> {
    let mut rows = Vec::new();
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let (path_part, desc) = match trimmed.split_once('#') {
            Some((p, d)) => (p.trim_end(), d.trim()),
            None => (trimmed, "—"),
        };
        rows.push(vec![format!("`{path_part}`"), desc.to_owned()]);
    }
    if rows.is_empty() {
        return None;
    }
    Some(SpecTable {
        headers: vec!["パス構成".to_owned(), "役割・説明".to_owned()],
        alignments: vec![Some(FlowAlign::Left), Some(FlowAlign::Left)],
        rows,
    })
}

// ---------------------------------------------------------------------------
// 7. Specification Diagnostics (Step 2: spec_diagnose)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct SpecDiagnostic {
    pub severity: &'static str, // "error" | "warning"
    pub kind: &'static str,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suggestion: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SpecDiagnosticsReport {
    pub defined_requirements: Vec<String>,
    pub referenced_requirements: Vec<String>,
    pub browser_spec_ids: Vec<String>,
    pub ui_spec_ids: Vec<String>,
    pub diagnostics: Vec<SpecDiagnostic>,
}

fn extract_req_ids(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let bytes = text.as_bytes();
    let mut i = 0;
    while i + 5 <= bytes.len() {
        if &bytes[i..i + 4] == b"REQ-" || &bytes[i..i + 4] == b"REQ_" {
            let start = i;
            i += 4;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            if i > start + 4 {
                let normalized = text[start..i].replace('_', "-");
                out.push(normalized);
            }
        } else {
            i += 1;
        }
    }
    out
}

/// Diagnoses cross-references inside a software specification Markdown document:
/// - `browser html` `data-spec-id="..."` ↔ `ui-spec` item `id` mismatches (orphan controls / dead spec rows)
/// - Requirement ID (`REQ-001`) coverage (defined in headings/tables vs referenced in `ui-spec`/`gherkin`/`traceability`/`openapi`)
/// - Unresolved `src=` external references when an optional `in_memory_files` map or `base_dir` is supplied
pub fn diagnose_markdown_specification(
    markdown: &str,
    base_dir: Option<&std::path::Path>,
    in_memory_files: Option<&BTreeMap<String, String>>,
) -> SpecDiagnosticsReport {
    let mut diagnostics = Vec::new();
    let mut defined_reqs = BTreeSet::new();
    let mut referenced_reqs = BTreeSet::new();
    let mut browser_ids = BTreeSet::new();
    let mut ui_ids = BTreeSet::new();

    let mut in_fence = false;
    let mut cur_fence_info = String::new();
    let mut cur_fence_body = String::new();

    for line in markdown.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("```") {
            if !in_fence {
                in_fence = true;
                cur_fence_info = trimmed.trim_start_matches('`').trim().to_owned();
                cur_fence_body.clear();
            } else {
                // Close fence and inspect
                let first = cur_fence_info.split_whitespace().next().unwrap_or("");
                // Check `src=...` external reference availability
                for tok in cur_fence_info.split_whitespace().skip(1) {
                    if let Some(src_path) = tok.strip_prefix("src=") {
                        let clean = src_path.trim_matches('"').trim_matches('\'');
                        let in_mem = in_memory_files
                            .is_some_and(|m| m.contains_key(clean) || m.contains_key(clean.trim_start_matches("./")));
                        let on_disk = base_dir.is_some_and(|d| d.join(clean).is_file());
                        if !in_mem && !on_disk {
                            diagnostics.push(SpecDiagnostic {
                                severity: "error",
                                kind: "missing_src_file",
                                message: format!("外部仕様参照 `src={clean}` が見つかりません。"),
                                suggestion: Some(format!("Vault 内に `{clean}` を配置するか、インライン記述へ切り替えてください。")),
                            });
                        }
                    }
                }
                if super::browser_html::arguments(&cur_fence_info).is_some() {
                    for id in super::browser_html::extract_browser_spec_ids(&cur_fence_body) {
                        browser_ids.insert(id);
                    }
                } else if matches!(first, "ui-spec" | "screen-spec") {
                    if let Ok(spec) = serde_saphyr::from_str::<UiSpec>(&cur_fence_body) {
                        for item in spec.items {
                            ui_ids.insert(item.id);
                            if let Some(req) = item.req {
                                for r in extract_req_ids(&req) {
                                    referenced_reqs.insert(r);
                                }
                            }
                        }
                    }
                } else if matches!(first, "gherkin" | "traceability" | "openapi" | "adr") {
                    for r in extract_req_ids(&cur_fence_body) {
                        referenced_reqs.insert(r);
                    }
                }
                in_fence = false;
                cur_fence_info.clear();
                cur_fence_body.clear();
            }
            continue;
        }
        if in_fence {
            cur_fence_body.push_str(line);
            cur_fence_body.push('\n');
        } else {
            // Outside fences: headings & table rows define requirements
            if trimmed.starts_with('#') || trimmed.starts_with('|') {
                for r in extract_req_ids(trimmed) {
                    defined_reqs.insert(r);
                }
            }
        }
    }

    // 1. Cross-check browser html data-spec-id <-> ui-spec items
    if !browser_ids.is_empty() || !ui_ids.is_empty() {
        for bid in &browser_ids {
            if !ui_ids.contains(bid) {
                diagnostics.push(SpecDiagnostic {
                    severity: "warning",
                    kind: "undocumented_ui_control",
                    message: format!("`browser html` の `data-spec-id=\"{bid}\"` が `ui-spec` に未定義です。"),
                    suggestion: Some(format!("`ui-spec` の `items:` に `id: {bid}` の行を追加してください。")),
                });
            }
        }
        if !browser_ids.is_empty() {
            for uid in &ui_ids {
                if !browser_ids.contains(uid) {
                    diagnostics.push(SpecDiagnostic {
                        severity: "warning",
                        kind: "orphan_ui_spec_item",
                        message: format!("`ui-spec` の項目 `{uid}` が `browser html` モック上に存在しません。"),
                        suggestion: Some(format!("対応する HTML 要素に `data-spec-id=\"{uid}\"` を付与するか、不要項目を削除してください。")),
                    });
                }
            }
        }
    }

    // 2. Cross-check defined REQ-* vs referenced REQ-*
    for req in &defined_reqs {
        if !referenced_reqs.contains(req) {
            diagnostics.push(SpecDiagnostic {
                severity: "warning",
                kind: "untraced_requirement",
                message: format!("要件 `{req}` が定義されていますが、`ui-spec` / `gherkin` / `traceability` / `adr` から未参照です。"),
                suggestion: Some(format!("受入条件（`gherkin`）または `ui-spec` の `req: {req}` で紐づけてください。")),
            });
        }
    }
    for req in &referenced_reqs {
        if !defined_reqs.contains(req) {
            diagnostics.push(SpecDiagnostic {
                severity: "error",
                kind: "undefined_requirement",
                message: format!("未定義の要件 ID `{req}` が参照されています。"),
                suggestion: Some(format!("要件一覧表または見出しに `{req}` の定義を追加してください。")),
            });
        }
    }

    SpecDiagnosticsReport {
        defined_requirements: defined_reqs.into_iter().collect(),
        referenced_requirements: referenced_reqs.into_iter().collect(),
        browser_spec_ids: browser_ids.into_iter().collect(),
        ui_spec_ids: ui_ids.into_iter().collect(),
        diagnostics,
    }
}

/// Expands `src=...` external specification fences (`openapi`, `json-schema`, `gherkin`, `dbml`,
/// `sql-ddl`, `bpmn`, `dmn`, `structurizr`, `wavedrom`, `ui-spec`) using an in-memory Vault map
/// so split specifications preview identically on WASM / GitHub Vault without local disk access.
pub fn inline_external_spec_sources(
    markdown: &str,
    in_memory_files: &BTreeMap<String, String>,
) -> Option<String> {
    if !markdown.contains("src=") || in_memory_files.is_empty() {
        return None;
    }
    let mut out = String::with_capacity(markdown.len() + 1024);
    let mut lines = markdown.lines().peekable();
    let mut changed = false;

    while let Some(line) = lines.next() {
        let trimmed = line.trim();
        if trimmed.starts_with("```") && trimmed.contains("src=") {
            let info = trimmed.trim_start_matches('`').trim();
            let src_val = info.split_whitespace().find_map(|tok| {
                tok.strip_prefix("src=")
                    .map(|v| v.trim_matches('"').trim_matches('\''))
            });
            if let Some(src_path) = src_val {
                let resolved = in_memory_files
                    .get(src_path)
                    .or_else(|| in_memory_files.get(src_path.trim_start_matches("./")));
                if let Some(body) = resolved {
                    // Collect any empty body up to the closing fence
                    let mut existing = Vec::new();
                    let mut closed = false;
                    for next_line in lines.by_ref() {
                        if next_line.trim() == "```" {
                            closed = true;
                            break;
                        }
                        existing.push(next_line);
                    }
                    if closed && existing.iter().all(|l| l.trim().is_empty()) {
                        // Strip `src=...` token and inline the resolved content!
                        let new_info: String = info
                            .split_whitespace()
                            .filter(|t| !t.starts_with("src="))
                            .collect::<Vec<_>>()
                            .join(" ");
                        out.push_str("```");
                        out.push_str(&new_info);
                        out.push('\n');
                        out.push_str(body);
                        if !body.ends_with('\n') {
                            out.push('\n');
                        }
                        out.push_str("```\n");
                        changed = true;
                        continue;
                    } else {
                        out.push_str(line);
                        out.push('\n');
                        for e in existing {
                            out.push_str(e);
                            out.push('\n');
                        }
                        if closed {
                            out.push_str("```\n");
                        }
                        continue;
                    }
                }
            }
        }
        out.push_str(line);
        out.push('\n');
    }

    if changed { Some(out) } else { None }
}

// ---------------------------------------------------------------------------
// 8. Step 4: Markdown Spec Diff -> Native Word Track Changes DOCX (w:ins / w:del)
// ---------------------------------------------------------------------------

/// Compares two Markdown specification revisions (`original_md` -> `revised_md`) and exports
/// a native Word `.docx` with real OOXML Track Changes (`<w:ins>` / `<w:del>`) across both
/// prose paragraphs and structured specification tables (`ui-spec`, `rev-history`, `adr`, `slo`, etc.).
pub fn export_markdown_spec_redline_docx(
    original_md: &str,
    revised_md: &str,
    author: &str,
    date_iso: &str,
    base_dir: Option<&std::path::Path>,
) -> Result<Vec<u8>, crate::Error> {
    let orig_opened = super::open_markdown_with_design_system_dirs(
        original_md.as_bytes().to_vec(),
        base_dir,
        None,
    )?;
    let mut rev_opened = super::open_markdown_with_design_system_dirs(
        revised_md.as_bytes().to_vec(),
        base_dir,
        None,
    )?;
    let orig_flow = orig_opened
        .presentation
        .flow
        .as_deref()
        .ok_or_else(|| crate::Error::new("元の Markdown から DOCX フローを生成できませんでした"))?;
    let rev_flow = rev_opened
        .presentation
        .flow
        .as_deref()
        .ok_or_else(|| crate::Error::new("改訂版 Markdown から DOCX フローを生成できませんでした"))?;

    let redlined = ibis_doc_model::compare::compare_documents(orig_flow, rev_flow, author, date_iso);
    rev_opened.presentation.flow = Some(std::sync::Arc::new(redlined));
    rev_opened
        .source
        .save(&rev_opened.presentation, crate::SaveOptions::default())
}

