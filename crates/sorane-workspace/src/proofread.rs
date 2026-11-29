// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
//! Document proofreading and spellcheck item extraction for the SoraneWorkspace Right Dock.

use ibis_doc_model::data_cleanse::CleanseSeverity;
use ibis_doc_model::doc_proofread::{ProofreadOptions, proofread_blocks};
use ibis_doc_model::{FlowRunKind, Presentation, ShapeKind, all_paragraphs};

use crate::outline::OutlineTarget;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkspaceProofreadItem {
    pub rule_label: String,
    pub matched: String,
    pub suggestion: Option<String>,
    pub message: String,
    pub severity: CleanseSeverity,
    pub target: OutlineTarget,
}

fn paragraph_plain_text(para: &ibis_doc_model::FlowParagraph) -> String {
    para.runs
        .iter()
        .filter_map(|run| match &run.kind {
            FlowRunKind::Text(s) => Some(s.as_str()),
            _ => None,
        })
        .collect()
}

/// Extract proofreading, consistency, and English spellcheck findings for the open document.
pub fn extract_proofread_items(pres: &Presentation) -> Vec<WorkspaceProofreadItem> {
    if let Some(flow) = pres.flow.as_deref() {
        let mut blocks: Vec<(u32, String)> = Vec::new();
        for para in all_paragraphs(flow) {
            let text = paragraph_plain_text(para);
            if !text.trim().is_empty() {
                blocks.push((para.id, text));
            }
        }
        return check_block_list(
            blocks
                .iter()
                .map(|(id, text)| (OutlineTarget::Paragraph(*id), text.as_str()))
                .collect(),
        );
    }

    if pres.workbook.is_some() {
        return Vec::new();
    }

    let mut blocks: Vec<(OutlineTarget, String)> = Vec::new();
    for slide in &pres.slides {
        for shape in &slide.shapes {
            if let Some(body) = shape.text_body() {
                let text = body.text();
                if !text.trim().is_empty() {
                    blocks.push((OutlineTarget::Slide(slide.id), text));
                }
            }
            if let ShapeKind::Table(table) = &shape.kind {
                for row in &table.rows {
                    for cell in row.cells.iter().filter(|c| !c.merged) {
                        let text = cell.text.text();
                        if !text.trim().is_empty() {
                            blocks.push((OutlineTarget::Slide(slide.id), text));
                        }
                    }
                }
            }
        }
    }
    check_block_list(
        blocks
            .iter()
            .map(|(target, text)| (target.clone(), text.as_str()))
            .collect(),
    )
}

fn check_block_list(blocks: Vec<(OutlineTarget, &str)>) -> Vec<WorkspaceProofreadItem> {
    let mut items = Vec::new();
    let texts: Vec<&str> = blocks.iter().map(|(_, t)| *t).collect();

    // 1. Japanese rule-based proofreading & consistency (doc_proofread)
    let report = proofread_blocks(&texts, &ProofreadOptions::default());
    for f in report.findings {
        let Some((target, _)) = blocks.get(f.block_index) else {
            continue;
        };
        items.push(WorkspaceProofreadItem {
            rule_label: f.rule_id.trim_start_matches("proofread.").to_string(),
            matched: f.matched,
            suggestion: f.suggestion,
            message: f.message,
            severity: f.severity,
            target: target.clone(),
        });
    }

    // 2. Offline English spellcheck & basic grammar
    for (target, text) in &blocks {
        for m in ibis_office_shell::spelling::check_by_settings(text, None) {
            let suggestion =
                ibis_office_shell::spelling::suggestions(text, m.start, m.end, None)
                    .into_iter()
                    .next();
            items.push(WorkspaceProofreadItem {
                rule_label: "spelling".to_string(),
                matched: m.word,
                suggestion,
                message: "スペルミスの可能性があります".to_string(),
                severity: CleanseSeverity::Warning,
                target: target.clone(),
            });
        }
        for g in ibis_office_shell::grammar::check_grammar(text) {
            items.push(WorkspaceProofreadItem {
                rule_label: "grammar".to_string(),
                matched: g.text,
                suggestion: g.suggestions.into_iter().next(),
                message: "文法・記述スタイルの確認候補".to_string(),
                severity: CleanseSeverity::Info,
                target: target.clone(),
            });
        }
    }

    items.truncate(200);
    items
}

#[cfg(test)]
mod tests {
    use super::*;
    use ibis_doc_model::{Block, FlowDocument, FlowParagraph, FlowRun, FlowRunStyle};
    use std::sync::Arc;

    #[test]
    fn extracts_japanese_and_english_issues_from_flow_document() {
        let mut flow = FlowDocument::default();
        let mut p1 = FlowParagraph::default();
        p1.id = 10;
        p1.runs.push(FlowRun::new(
            FlowRunKind::Text("まず最初にサーバーを見れるか確認します。".into()),
            FlowRunStyle::default(),
        ));
        let mut p2 = FlowParagraph::default();
        p2.id = 20;
        p2.runs.push(FlowRun::new(
            FlowRunKind::Text("サーバの recieve テスト。".into()),
            FlowRunStyle::default(),
        ));
        flow.body.push(Block::Paragraph(p1));
        flow.body.push(Block::Paragraph(p2));

        let mut pres = Presentation::default();
        pres.flow = Some(Arc::new(flow));

        let items = extract_proofread_items(&pres);
        assert!(items.iter().any(|i| i.matched == "まず最初に" && i.target == OutlineTarget::Paragraph(10)));
        assert!(items.iter().any(|i| i.matched == "見れる" && i.target == OutlineTarget::Paragraph(10)));
        assert!(items.iter().any(|i| i.rule_label == "spelling" && i.matched == "recieve" && i.target == OutlineTarget::Paragraph(20)));
    }
}
