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
            | "state-table"
            | "protobuf"
            | "proto"
            | "graphql"
            | "asyncapi"
            | "test-vectors"
            | "finding"
            | "vuln"
            | "fw-rule"
            | "network-matrix"
            | "iam-matrix"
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
        "state-table" => render_state_table(content),
        "protobuf" | "proto" => render_protobuf_table(content),
        "graphql" => render_graphql_table(content),
        "asyncapi" => render_asyncapi_table(content),
        "test-vectors" => render_test_vectors_table(content),
        "finding" | "vuln" => super::security_blocks::render_finding_docx(content),
        "fw-rule" | "network-matrix" => render_fw_rule_table(content),
        "iam-matrix" => render_iam_matrix_table(content),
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
        let mut zmeta = Vec::new();
        for key in ["boundary", "provider", "region", "cidr", "account"] {
            if let Some(s) = z.get(key).and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty()) {
                zmeta.push(s);
            }
        }
        let zdisplay = if zmeta.is_empty() {
            zlabel.to_owned()
        } else {
            format!("{zlabel} ({})", zmeta.join(" / "))
        };
        if let Some(nodes) = z.get("nodes").and_then(|v| v.as_array()) {
            for n in nodes {
                let id = n.get("id").and_then(|v| v.as_str()).unwrap_or("");
                let label = n.get("label").and_then(|v| v.as_str()).unwrap_or(id);
                let sub = n.get("sub").and_then(|v| v.as_str()).unwrap_or("—");
                let icon = n.get("icon").and_then(|v| v.as_str()).unwrap_or("service");
                rows.push(vec![
                    zdisplay.clone(),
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
    let mut closed_arch_nodes = BTreeSet::new();
    let mut arch_edges: Vec<(String, String, bool)> = Vec::new();
    let mut fw_pairs: BTreeSet<(String, String)> = BTreeSet::new();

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
                if super::sorane_mark_bridge::is_browser_html_info(&cur_fence_info) {
                    for id in super::sorane_mark_bridge::extract_browser_spec_ids(&cur_fence_body) {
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
                } else if first == "state-table" {
                    check_state_table_diagnostics(&cur_fence_body, &mut diagnostics);
                } else if matches!(first, "arch" | "c4") {
                    collect_arch_topology(
                        &cur_fence_body,
                        &mut closed_arch_nodes,
                        &mut arch_edges,
                    );
                } else if matches!(first, "fw-rule" | "network-matrix") {
                    collect_fw_rules(
                        &cur_fence_body,
                        &closed_arch_nodes,
                        &mut fw_pairs,
                        &mut diagnostics,
                    );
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

    // 3. Cross-check arch edges <-> fw-rule matrix when both exist
    if !arch_edges.is_empty() && !fw_pairs.is_empty() {
        for (from, to, bidir) in &arch_edges {
            let direct = fw_pairs.contains(&(from.clone(), to.clone()));
            let reverse = *bidir && fw_pairs.contains(&(to.clone(), from.clone()));
            if !direct && !reverse {
                diagnostics.push(SpecDiagnostic {
                    severity: "warning",
                    kind: "cloud_arch_edge_missing_fw_rule",
                    message: format!("構成図 `arch` の通信 `{from} -> {to}` に対応するルールが `fw-rule` に見つかりません。"),
                    suggestion: Some(format!("`fw-rule` の `rules:` に `- {{ src: {from}, dst: {to}, proto: tcp, port: 443, action: ALLOW }}` の形式でルールを追加してください。")),
                });
            }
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

// ---------------------------------------------------------------------------
// 9. State Transition Table (```state-table) + Reachability Linter
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize)]
struct StateTableSpec {
    #[serde(default)]
    initial: Option<String>,
    #[serde(default)]
    states: Vec<String>,
    #[serde(default)]
    events: Vec<String>,
    #[serde(default)]
    transitions: Vec<StateTransition>,
    #[serde(default)]
    strict: bool,
}

#[derive(Debug, Clone, Deserialize)]
struct StateTransition {
    from: String,
    event: String,
    to: String,
    #[serde(default)]
    action: Option<String>,
    #[serde(default)]
    guard: Option<String>,
}

fn render_state_table(content: &str) -> Option<SpecTable> {
    let spec: StateTableSpec = serde_saphyr::from_str(content).ok()?;
    if spec.states.is_empty() || spec.events.is_empty() {
        return None;
    }
    let mut headers = vec!["状態 \\ イベント".to_owned()];
    headers.extend(spec.events.iter().cloned());
    let mut alignments = vec![Some(FlowAlign::Left)];
    alignments.extend(spec.events.iter().map(|_| Some(FlowAlign::Left)));

    let mut rows = Vec::with_capacity(spec.states.len());
    for st in &spec.states {
        let is_init = spec.initial.as_deref() == Some(st.as_str());
        let mut row = vec![if is_init {
            format!("▶ **{st}**")
        } else {
            format!("**{st}**")
        }];
        for ev in &spec.events {
            let matches: Vec<String> = spec
                .transitions
                .iter()
                .filter(|t| t.from == *st && t.event == *ev)
                .map(|t| {
                    let mut cell = format!("→ `{}`", t.to);
                    if let Some(ref g) = t.guard {
                        cell.push_str(&format!(" [{g}]"));
                    }
                    if let Some(ref a) = t.action {
                        cell.push_str(&format!(" / {a}"));
                    }
                    cell
                })
                .collect();
            row.push(if matches.is_empty() {
                "—".to_owned()
            } else {
                matches.join("; ")
            });
        }
        rows.push(row);
    }

    Some(SpecTable {
        headers,
        alignments,
        rows,
    })
}

fn check_state_table_diagnostics(content: &str, diagnostics: &mut Vec<SpecDiagnostic>) {
    let Ok(spec) = serde_saphyr::from_str::<StateTableSpec>(content) else {
        return;
    };
    let declared: BTreeSet<&str> = spec.states.iter().map(String::as_str).collect();
    for tr in &spec.transitions {
        if !declared.contains(tr.from.as_str()) {
            diagnostics.push(SpecDiagnostic {
                severity: "error",
                kind: "unknown_transition_state",
                message: format!("`state-table` の遷移元状態 `{}` が `states:` に未定義です。", tr.from),
                suggestion: Some(format!("`states:` に `{}` を追加してください。", tr.from)),
            });
        }
        if !declared.contains(tr.to.as_str()) {
            diagnostics.push(SpecDiagnostic {
                severity: "error",
                kind: "unknown_transition_state",
                message: format!("`state-table` の遷移先状態 `{}` が `states:` に未定義です。", tr.to),
                suggestion: Some(format!("`states:` に `{}` を追加してください。", tr.to)),
            });
        }
    }

    if let Some(init) = spec.initial.as_deref().or_else(|| spec.states.first().map(String::as_str)) {
        let mut visited: BTreeSet<&str> = BTreeSet::new();
        let mut queue = std::collections::VecDeque::new();
        visited.insert(init);
        queue.push_back(init);
        while let Some(cur) = queue.pop_front() {
            for tr in &spec.transitions {
                if tr.from == cur && !visited.contains(tr.to.as_str()) {
                    visited.insert(tr.to.as_str());
                    queue.push_back(tr.to.as_str());
                }
            }
        }
        for st in &spec.states {
            if !visited.contains(st.as_str()) {
                diagnostics.push(SpecDiagnostic {
                    severity: "warning",
                    kind: "unreachable_state",
                    message: format!("`state-table` の状態 `{st}` は初期状態 `{init}` から到達不能です。"),
                    suggestion: Some(format!("`to: {st}` の遷移を追加するか、不要な状態を削除してください。")),
                });
            }
        }
    }

    if spec.strict {
        for st in &spec.states {
            for ev in &spec.events {
                if !spec.transitions.iter().any(|t| t.from == *st && t.event == *ev) {
                    diagnostics.push(SpecDiagnostic {
                        severity: "warning",
                        kind: "missing_state_transition",
                        message: format!("`state-table` で状態 `{st}` × イベント `{ev}` の遷移が未定義です。"),
                        suggestion: Some("無視・エラー遷移を含め全セルを明示してください。".to_owned()),
                    });
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 10. Non-REST API Contracts: Protobuf (gRPC), GraphQL, AsyncAPI
// ---------------------------------------------------------------------------

fn render_protobuf_table(content: &str) -> Option<SpecTable> {
    let mut rows = Vec::new();
    let mut current_container = String::new();
    let mut container_kind = "";
    for raw in content.lines() {
        let line = raw.split("//").next().unwrap_or("").trim();
        if line.is_empty() || line.starts_with("syntax") || line.starts_with("package") || line.starts_with("import") {
            continue;
        }
        if let Some(rest) = line.strip_prefix("service ") {
            current_container = rest.split(['{', ' ']).next().unwrap_or("").to_owned();
            container_kind = "service";
            continue;
        }
        if let Some(rest) = line.strip_prefix("message ") {
            current_container = rest.split(['{', ' ']).next().unwrap_or("").to_owned();
            container_kind = "message";
            continue;
        }
        if line == "}" {
            current_container.clear();
            container_kind = "";
            continue;
        }
        if container_kind == "service" && line.starts_with("rpc ") {
            let sig = line.trim_start_matches("rpc ").trim_end_matches([';', '{', ' ']);
            let name = sig.split('(').next().unwrap_or(sig).trim();
            rows.push(vec![
                format!("**service** `{current_container}`"),
                format!("`rpc {name}`"),
                format!("`{sig}`"),
            ]);
        } else if container_kind == "message" && line.contains('=') {
            let before_eq = line.split('=').next().unwrap_or("").trim();
            let tag = line
                .split('=')
                .nth(1)
                .unwrap_or("")
                .trim()
                .trim_end_matches(';');
            let parts: Vec<&str> = before_eq.split_whitespace().collect();
            if parts.len() >= 2 {
                let field_name = parts[parts.len() - 1];
                let field_type = parts[..parts.len() - 1].join(" ");
                rows.push(vec![
                    format!("message `{current_container}`"),
                    format!("`{field_name}` (#{tag})"),
                    format!("`{field_type}`"),
                ]);
            }
        }
    }
    if rows.is_empty() {
        return None;
    }
    Some(SpecTable {
        headers: vec![
            "Service / Message".to_owned(),
            "RPC / Field".to_owned(),
            "Signature / Type".to_owned(),
        ],
        alignments: vec![Some(FlowAlign::Left), Some(FlowAlign::Left), Some(FlowAlign::Left)],
        rows,
    })
}

fn render_graphql_table(content: &str) -> Option<SpecTable> {
    let mut rows = Vec::new();
    let mut cur_type = String::new();
    let mut cur_kind = String::new();
    for raw in content.lines() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        for kw in ["type ", "input ", "interface ", "enum "] {
            if let Some(rest) = line.strip_prefix(kw) {
                cur_kind = kw.trim().to_owned();
                cur_type = rest.split(['{', ' ']).next().unwrap_or("").to_owned();
                break;
            }
        }
        if line.starts_with("type ")
            || line.starts_with("input ")
            || line.starts_with("interface ")
            || line.starts_with("enum ")
        {
            continue;
        }
        if line == "}" {
            cur_type.clear();
            cur_kind.clear();
            continue;
        }
        if !cur_type.is_empty() {
            if let Some((lhs, rhs)) = line.split_once(':') {
                rows.push(vec![
                    format!("{cur_kind} `{cur_type}`"),
                    format!("`{}`", lhs.trim()),
                    format!("`{}`", rhs.trim()),
                ]);
            } else if cur_kind == "enum" {
                rows.push(vec![
                    format!("enum `{cur_type}`"),
                    format!("`{line}`"),
                    "enum value".to_owned(),
                ]);
            }
        }
    }
    if rows.is_empty() {
        return None;
    }
    Some(SpecTable {
        headers: vec![
            "GraphQL Type".to_owned(),
            "Field / Operation".to_owned(),
            "Return / Field Type".to_owned(),
        ],
        alignments: vec![Some(FlowAlign::Left), Some(FlowAlign::Left), Some(FlowAlign::Left)],
        rows,
    })
}

fn render_asyncapi_table(content: &str) -> Option<SpecTable> {
    let val: serde_json::Value = serde_saphyr::from_str(content).ok()?;
    let channels = val.get("channels")?.as_object()?;
    let mut rows = Vec::new();
    for (ch_name, ch_val) in channels {
        let desc = ch_val
            .get("description")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        for dir in ["publish", "subscribe"] {
            if let Some(op) = ch_val.get(dir) {
                let summary = op
                    .get("summary")
                    .and_then(|v| v.as_str())
                    .unwrap_or(desc);
                let msg = op
                    .get("message")
                    .and_then(|m| m.get("name").or_else(|| m.get("$ref")).and_then(|v| v.as_str()))
                    .unwrap_or("payload");
                rows.push(vec![
                    format!("`{ch_name}`"),
                    format!("**{}**", dir.to_ascii_uppercase()),
                    format!("`{msg}`"),
                    summary.to_owned(),
                ]);
            }
        }
    }
    if rows.is_empty() {
        return None;
    }
    Some(SpecTable {
        headers: vec![
            "Channel / Topic".to_owned(),
            "Direction".to_owned(),
            "Message".to_owned(),
            "Description".to_owned(),
        ],
        alignments: vec![
            Some(FlowAlign::Left),
            Some(FlowAlign::Center),
            Some(FlowAlign::Left),
            Some(FlowAlign::Left),
        ],
        rows,
    })
}

// ---------------------------------------------------------------------------
// 11. Protocol / Crypto Test Vectors (```test-vectors)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize)]
struct TestVectorsSpec {
    #[serde(default)]
    suite: Option<String>,
    #[serde(default)]
    algorithm: Option<String>,
    #[serde(default)]
    vectors: Vec<TestVectorEntry>,
}

#[derive(Debug, Clone, Deserialize)]
struct TestVectorEntry {
    id: String,
    #[serde(default)]
    description: Option<String>,
    input: String,
    #[serde(default)]
    key: Option<String>,
    #[serde(default)]
    nonce: Option<String>,
    expected: String,
}

fn chunk_hex_or_b64(s: &str) -> String {
    if s.len() <= 24 || s.contains(' ') {
        return format!("`{s}`");
    }
    let chunks: Vec<&str> = s
        .as_bytes()
        .chunks(16)
        .filter_map(|c| std::str::from_utf8(c).ok())
        .collect();
    format!("`{}`", chunks.join(" "))
}

fn render_test_vectors_table(content: &str) -> Option<SpecTable> {
    let spec: TestVectorsSpec = serde_saphyr::from_str(content).ok()?;
    if spec.vectors.is_empty() {
        return None;
    }
    let mut rows = Vec::new();
    if spec.suite.is_some() || spec.algorithm.is_some() {
        rows.push(vec![
            "**Suite**".to_owned(),
            spec.suite.unwrap_or_else(|| "Test Vectors".to_owned()),
            format!("Alg: `{}`", spec.algorithm.unwrap_or_else(|| "—".to_owned())),
            "—".to_owned(),
        ]);
    }
    for v in spec.vectors {
        let mut params = vec![format!("in: {}", chunk_hex_or_b64(&v.input))];
        if let Some(ref k) = v.key {
            params.push(format!("key: {}", chunk_hex_or_b64(k)));
        }
        if let Some(ref n) = v.nonce {
            params.push(format!("nonce: {}", chunk_hex_or_b64(n)));
        }
        rows.push(vec![
            format!("`{}`", v.id),
            v.description.unwrap_or_else(|| "—".to_owned()),
            params.join(" / "),
            chunk_hex_or_b64(&v.expected),
        ]);
    }
    Some(SpecTable {
        headers: vec![
            "Vector ID".to_owned(),
            "Description".to_owned(),
            "Input / Key / Nonce".to_owned(),
            "Expected Output".to_owned(),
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

// ---------------------------------------------------------------------------
// 12. Cloud Network / Firewall Matrix (```fw-rule / ```network-matrix)
//     & IAM / RBAC Matrix (```iam-matrix)
// ---------------------------------------------------------------------------

fn value_str<'a>(obj: &'a serde_json::Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter()
        .find_map(|k| obj.get(*k).and_then(|v| v.as_str()))
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn value_scalar(obj: &serde_json::Value, keys: &[&str]) -> Option<String> {
    for k in keys {
        if let Some(v) = obj.get(*k) {
            match v {
                serde_json::Value::String(s) if !s.trim().is_empty() => {
                    return Some(s.trim().to_owned());
                }
                serde_json::Value::Number(n) => return Some(n.to_string()),
                serde_json::Value::Bool(b) => return Some(b.to_string()),
                _ => {}
            }
        }
    }
    None
}

fn render_fw_rule_table(content: &str) -> Option<SpecTable> {
    let val: serde_json::Value = serde_saphyr::from_str(content).ok()?;
    let rules = val
        .get("rules")
        .or_else(|| val.get("entries"))
        .and_then(|v| v.as_array())?;
    if rules.is_empty() {
        return None;
    }
    let mut rows = Vec::new();
    for (idx, r) in rules.iter().enumerate() {
        let id = value_str(r, &["id"]).map(str::to_owned).unwrap_or_else(|| format!("FW-{:03}", idx + 1));
        let src = value_str(r, &["src", "source", "from"]).unwrap_or("—");
        let dst = value_str(r, &["dst", "dest", "destination", "to"]).unwrap_or("—");
        let proto = value_str(r, &["protocol", "proto"]).unwrap_or("TCP");
        let port = value_scalar(r, &["port", "ports"]).unwrap_or_else(|| "—".to_owned());
        let dir = value_str(r, &["direction", "dir"]).unwrap_or("inbound");
        let net = value_str(r, &["network", "boundary", "zone"]).unwrap_or("—");
        let enc = value_str(r, &["encryption", "tls"]).unwrap_or("—");
        let action = value_str(r, &["action"]).unwrap_or("ALLOW");
        let purpose = value_str(r, &["purpose", "description", "note"]).unwrap_or("—");
        rows.push(vec![
            format!("`{id}`"),
            format!("`{src}` → `{dst}`"),
            format!("`{proto}/{port}` ({dir})"),
            format!("{action} / {net} / {enc}"),
            purpose.to_owned(),
        ]);
    }
    Some(SpecTable {
        headers: vec![
            "Rule ID".to_owned(),
            "送信元 → 宛先".to_owned(),
            "プロトコル / ポート".to_owned(),
            "制御 / 境界 / 暗号化".to_owned(),
            "用途・根拠".to_owned(),
        ],
        alignments: vec![
            Some(FlowAlign::Center),
            Some(FlowAlign::Left),
            Some(FlowAlign::Left),
            Some(FlowAlign::Left),
            Some(FlowAlign::Left),
        ],
        rows,
    })
}

fn render_iam_matrix_table(content: &str) -> Option<SpecTable> {
    let val: serde_json::Value = serde_saphyr::from_str(content).ok()?;
    let entries = val
        .get("roles")
        .or_else(|| val.get("entries"))
        .or_else(|| val.get("rules"))
        .and_then(|v| v.as_array())?;
    if entries.is_empty() {
        return None;
    }
    let mut rows = Vec::new();
    for item in entries {
        let role = value_str(item, &["role", "name", "id"]).unwrap_or("—");
        let csp = value_str(item, &["provider", "csp"]).unwrap_or("—");
        let principal = value_str(item, &["principal", "subject", "assignee"]).unwrap_or("—");
        let resource = value_str(item, &["resource", "scope", "target"]).unwrap_or("*");
        let actions = if let Some(arr) = item.get("actions").and_then(|v| v.as_array()) {
            let list: Vec<&str> = arr.iter().filter_map(|v| v.as_str()).collect();
            if list.is_empty() { "—".to_owned() } else { list.join(", ") }
        } else {
            value_str(item, &["actions", "action", "permissions"])
                .unwrap_or("—")
                .to_owned()
        };
        let cond = value_str(item, &["condition", "mfa", "boundary"]).unwrap_or("—");
        let rationale = value_str(item, &["rationale", "purpose", "description"]).unwrap_or("—");
        let cond_suffix = if cond == "—" {
            String::new()
        } else {
            format!(" [条件: {cond}]")
        };
        rows.push(vec![
            format!("**{role}** (`{csp}`)"),
            principal.to_owned(),
            format!("`{resource}`"),
            format!("`{actions}`"),
            format!("{rationale}{cond_suffix}"),
        ]);
    }
    Some(SpecTable {
        headers: vec![
            "ロール / CSP".to_owned(),
            "プリンシパル".to_owned(),
            "対象リソース".to_owned(),
            "許可アクション".to_owned(),
            "最小権限根拠 / 条件".to_owned(),
        ],
        alignments: vec![
            Some(FlowAlign::Left),
            Some(FlowAlign::Left),
            Some(FlowAlign::Left),
            Some(FlowAlign::Left),
            Some(FlowAlign::Left),
        ],
        rows,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_fw_rule_and_iam_matrix_and_arch_zone_metadata() {
        assert!(is_docx_spec_table_block("fw-rule"));
        assert!(is_docx_spec_table_block("network-matrix"));
        assert!(is_docx_spec_table_block("iam-matrix"));

        let fw_yaml = r#"
rules:
  - id: FW-001
    src: lgwan-gw
    dst: aws-tgw
    port: 4500
    protocol: UDP
    direction: bidirectional
    network: closed
    encryption: IPsec
    purpose: 閉域接続
"#;
        let fw = render_docx_spec_table("fw-rule", fw_yaml).expect("fw-rule table");
        assert_eq!(fw.rows.len(), 1);
        assert!(fw.rows[0][0].contains("FW-001"));
        assert!(fw.rows[0][1].contains("lgwan-gw"));
        assert!(fw.rows[0][2].contains("UDP/4500"));

        let iam_yaml = r#"
roles:
  - role: ecs-task
    provider: aws
    principal: ECS Fargate
    resource: arn:aws:s3:::gov/*
    actions: ["s3:GetObject", "s3:PutObject"]
    condition: vpc-endpoint
    rationale: 最小権限
"#;
        let iam = render_docx_spec_table("iam-matrix", iam_yaml).expect("iam-matrix table");
        assert_eq!(iam.rows.len(), 1);
        assert!(iam.rows[0][0].contains("ecs-task"));
        assert!(iam.rows[0][3].contains("s3:GetObject, s3:PutObject"));

        let arch_yaml = r#"
zones:
  - id: oci-db
    label: OCI 基幹DB
    boundary: closed
    provider: oci
    region: ap-tokyo-1
    cidr: 10.30.0.0/16
    nodes:
      - { id: atp, label: Autonomous DB, icon: oci:autonomous-database }
  - id: sakura-dr
    label: さくら公開基盤
    boundary: internet
    provider: sakura
    region: is1a
    nodes:
      - { id: app, label: 住民ポータル, icon: sakura:cloud-server }
"#;
        let arch = render_docx_spec_table("arch", arch_yaml).expect("arch table");
        assert_eq!(arch.rows.len(), 2);
        assert!(arch.rows[0][0].contains("closed"));
        assert!(arch.rows[0][0].contains("ap-tokyo-1"));
        assert!(arch.rows[0][2].contains("oci:autonomous-database"));
        assert!(arch.rows[1][2].contains("sakura:cloud-server"));
    }

    #[test]
    fn diagnoses_arch_fw_rule_mismatch_and_open_cidr_to_closed_zone() {
        let md = r#"
```arch
zones:
  - id: core
    label: Closed Core
    boundary: closed
    nodes:
      - { id: ecs, label: API }
      - { id: db, label: DB }
edges:
  - ecs -> db: TLS
```

```fw-rule
rules:
  - id: FW-001
    src: 0.0.0.0/0
    dst: db
    port: 1522
    network: closed
```
"#;
        let report = diagnose_markdown_specification(md, None, None);
        assert!(
            report
                .diagnostics
                .iter()
                .any(|d| d.kind == "cloud_open_cidr_to_closed_zone")
        );
        assert!(
            report
                .diagnostics
                .iter()
                .any(|d| d.kind == "cloud_arch_edge_missing_fw_rule")
        );
    }
}

fn collect_arch_topology(
    content: &str,
    closed_nodes: &mut BTreeSet<String>,
    edges_out: &mut Vec<(String, String, bool)>,
) {
    let Ok(val) = serde_saphyr::from_str::<serde_json::Value>(content) else {
        return;
    };
    if let Some(zones) = val.get("zones").and_then(|v| v.as_array()) {
        for z in zones {
            let boundary = z
                .get("boundary")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();
            let is_closed = matches!(boundary.as_str(), "closed" | "lgwan");
            if is_closed
                && let Some(nodes) = z.get("nodes").and_then(|v| v.as_array())
            {
                for n in nodes {
                    if let Some(id) = n.get("id").and_then(|v| v.as_str()) {
                        closed_nodes.insert(id.trim().to_owned());
                    }
                }
            }
        }
    }
    if let Some(edges) = val.get("edges").and_then(|v| v.as_array()) {
        for e in edges {
            match e {
                serde_json::Value::Object(map) => {
                    if let (Some(f), Some(t)) = (
                        map.get("from").and_then(|v| v.as_str()),
                        map.get("to").and_then(|v| v.as_str()),
                    ) {
                        let bidir = map.get("bidirectional").and_then(|v| v.as_bool()).unwrap_or(false);
                        edges_out.push((f.trim().to_owned(), t.trim().to_owned(), bidir));
                    } else if let Some((k, _)) = map.iter().next() {
                        parse_arch_edge_str(k, edges_out);
                    }
                }
                serde_json::Value::String(s) => {
                    let chain = s.split(':').next().unwrap_or(s);
                    parse_arch_edge_str(chain, edges_out);
                }
                _ => {}
            }
        }
    }
}

fn parse_arch_edge_str(expr: &str, out: &mut Vec<(String, String, bool)>) {
    for op in ["<-->", "<->", "-->", "->"] {
        if let Some((lhs, rhs)) = expr.split_once(op) {
            let from = lhs.trim();
            let to = rhs.trim();
            if !from.is_empty() && !to.is_empty() {
                out.push((from.to_owned(), to.to_owned(), op.starts_with('<')));
            }
            return;
        }
    }
}

fn collect_fw_rules(
    content: &str,
    closed_nodes: &BTreeSet<String>,
    fw_pairs: &mut BTreeSet<(String, String)>,
    diagnostics: &mut Vec<SpecDiagnostic>,
) {
    let Ok(val) = serde_saphyr::from_str::<serde_json::Value>(content) else {
        return;
    };
    let Some(rules) = val
        .get("rules")
        .or_else(|| val.get("entries"))
        .and_then(|v| v.as_array())
    else {
        return;
    };
    for r in rules {
        let src = value_str(r, &["src", "source", "from"]).unwrap_or("");
        let dst = value_str(r, &["dst", "dest", "destination", "to"]).unwrap_or("");
        let net = value_str(r, &["network", "boundary", "zone"])
            .unwrap_or("")
            .to_ascii_lowercase();
        let action = value_str(r, &["action"]).unwrap_or("ALLOW").to_ascii_uppercase();
        if !src.is_empty() && !dst.is_empty() {
            fw_pairs.insert((src.to_owned(), dst.to_owned()));
            let open_src = src == "0.0.0.0/0" || src.eq_ignore_ascii_case("internet");
            let closed_dst = closed_nodes.contains(dst) || matches!(net.as_str(), "closed" | "lgwan");
            if open_src && closed_dst && action != "DENY" {
                diagnostics.push(SpecDiagnostic {
                    severity: "warning",
                    kind: "cloud_open_cidr_to_closed_zone",
                    message: format!("閉域対象 `{dst}` に対して `{src}` からの許可ルールが設定されています。"),
                    suggestion: Some("送信元 CIDR を限定するか、境界ゲートウェイ経由の通信に変更してください。".to_owned()),
                });
            }
        }
    }
}



