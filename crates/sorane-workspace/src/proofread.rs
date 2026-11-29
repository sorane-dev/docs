// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
//! Document proofreading and spellcheck item extraction for the SoraneWorkspace Right Dock.

use std::sync::Arc;

use ibis_doc_model::data_cleanse::CleanseSeverity;
use ibis_doc_model::doc_proofread::{ProofreadOptions, proofread_blocks};
use ibis_doc_model::{
    Block, Command, FlowParagraph, FlowRunKind, Presentation, ShapeId, ShapeKind, SlideId,
    all_paragraphs,
};

use crate::outline::OutlineTarget;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProofreadEditTarget {
    FlowParagraph(u32),
    SlideShape {
        slide_id: SlideId,
        shape_id: ShapeId,
    },
    SlideTableCell {
        slide_id: SlideId,
        shape_id: ShapeId,
        row: usize,
        col: usize,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkspaceProofreadItem {
    pub rule_label: String,
    pub matched: String,
    pub suggestion: Option<String>,
    pub message: String,
    pub severity: CleanseSeverity,
    pub target: OutlineTarget,
    pub edit_target: ProofreadEditTarget,
}

fn paragraph_plain_text(para: &FlowParagraph) -> String {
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
        let mut blocks: Vec<(OutlineTarget, ProofreadEditTarget, String)> = Vec::new();
        for para in all_paragraphs(flow) {
            let text = paragraph_plain_text(para);
            if !text.trim().is_empty() {
                blocks.push((
                    OutlineTarget::Paragraph(para.id),
                    ProofreadEditTarget::FlowParagraph(para.id),
                    text,
                ));
            }
        }
        return check_block_list(
            blocks
                .iter()
                .map(|(t, et, text)| (t.clone(), et.clone(), text.as_str()))
                .collect(),
        );
    }

    if pres.workbook.is_some() {
        return Vec::new();
    }

    let mut blocks: Vec<(OutlineTarget, ProofreadEditTarget, String)> = Vec::new();
    for slide in &pres.slides {
        for shape in &slide.shapes {
            if let Some(body) = shape.text_body() {
                let text = body.text();
                if !text.trim().is_empty() {
                    blocks.push((
                        OutlineTarget::Slide(slide.id),
                        ProofreadEditTarget::SlideShape {
                            slide_id: slide.id,
                            shape_id: shape.id,
                        },
                        text,
                    ));
                }
            }
            if let ShapeKind::Table(table) = &shape.kind {
                for (r_idx, row) in table.rows.iter().enumerate() {
                    for (c_idx, cell) in row.cells.iter().enumerate() {
                        if cell.merged {
                            continue;
                        }
                        let text = cell.text.text();
                        if !text.trim().is_empty() {
                            blocks.push((
                                OutlineTarget::Slide(slide.id),
                                ProofreadEditTarget::SlideTableCell {
                                    slide_id: slide.id,
                                    shape_id: shape.id,
                                    row: r_idx,
                                    col: c_idx,
                                },
                                text,
                            ));
                        }
                    }
                }
            }
        }
    }
    check_block_list(
        blocks
            .iter()
            .map(|(target, et, text)| (target.clone(), et.clone(), text.as_str()))
            .collect(),
    )
}

fn check_block_list(
    blocks: Vec<(OutlineTarget, ProofreadEditTarget, &str)>,
) -> Vec<WorkspaceProofreadItem> {
    let mut items = Vec::new();
    let texts: Vec<&str> = blocks.iter().map(|(_, _, t)| *t).collect();

    // 1. Japanese rule-based proofreading & consistency (doc_proofread)
    let report = proofread_blocks(&texts, &ProofreadOptions::default());
    for f in report.findings {
        let Some((target, edit_target, _)) = blocks.get(f.block_index) else {
            continue;
        };
        items.push(WorkspaceProofreadItem {
            rule_label: f.rule_id.trim_start_matches("proofread.").to_string(),
            matched: f.matched,
            suggestion: f.suggestion,
            message: f.message,
            severity: f.severity,
            target: target.clone(),
            edit_target: edit_target.clone(),
        });
    }

    // 2. Offline English spellcheck & basic grammar
    for (target, edit_target, text) in &blocks {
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
                edit_target: edit_target.clone(),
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
                edit_target: edit_target.clone(),
            });
        }
    }

    items.truncate(200);
    items
}

fn replace_in_flow_blocks(
    blocks: &mut [Block],
    para_id: u32,
    matched: &str,
    suggestion: &str,
) -> bool {
    for block in blocks {
        match block {
            Block::Paragraph(para) if para.id == para_id => {
                // Fast path: matched text is inside a single run
                for run in &mut para.runs {
                    if let FlowRunKind::Text(text) = &mut run.kind {
                        if text.contains(matched) {
                            *text = text.replacen(matched, suggestion, 1);
                            return true;
                        }
                    }
                }
                // Fallback: matched spans across multiple runs
                let full = paragraph_plain_text(para);
                if full.contains(matched) {
                    let replaced = full.replacen(matched, suggestion, 1);
                    let mut placed = false;
                    for run in &mut para.runs {
                        if let FlowRunKind::Text(text) = &mut run.kind {
                            if !placed {
                                *text = replaced.clone();
                                placed = true;
                            } else {
                                text.clear();
                            }
                        }
                    }
                    return placed;
                }
                return false;
            }
            Block::Paragraph(_) => {}
            Block::Table(table) => {
                for row in &mut table.rows {
                    for cell in &mut row.cells {
                        if replace_in_flow_blocks(&mut cell.blocks, para_id, matched, suggestion) {
                            return true;
                        }
                    }
                }
            }
        }
    }
    false
}

/// Build an undoable [`Command`] to apply a proofreading suggestion to `pres`.
pub fn apply_proofread_suggestion(
    pres: &Presentation,
    item: &WorkspaceProofreadItem,
) -> Option<Command> {
    let suggestion = item.suggestion.as_deref()?;
    if item.matched.is_empty() || item.matched == suggestion {
        return None;
    }

    match &item.edit_target {
        ProofreadEditTarget::FlowParagraph(para_id) => {
            let mut next_pres = pres.clone();
            let flow_arc = next_pres.flow.as_mut()?;
            let flow = Arc::make_mut(flow_arc);
            if replace_in_flow_blocks(&mut flow.body, *para_id, &item.matched, suggestion) {
                Some(Command::ReplacePresentation(Box::new(next_pres)))
            } else {
                None
            }
        }
        ProofreadEditTarget::SlideShape { slide_id, shape_id } => {
            let slide = pres.slides.iter().find(|s| s.id == *slide_id)?;
            let shape = slide.shapes.iter().find(|sh| sh.id == *shape_id)?;
            let text = shape.text_body()?.text();
            if !text.contains(&item.matched) {
                return None;
            }
            let replaced = text.replacen(&item.matched, suggestion, 1);
            Some(Command::SetText {
                slide: *slide_id,
                shape: *shape_id,
                text: replaced,
            })
        }
        ProofreadEditTarget::SlideTableCell {
            slide_id,
            shape_id,
            row,
            col,
        } => {
            let mut next_pres = pres.clone();
            let slide = next_pres.slides.iter_mut().find(|s| s.id == *slide_id)?;
            let shape = slide.shapes.iter_mut().find(|sh| sh.id == *shape_id)?;
            let ShapeKind::Table(table) = &mut shape.kind else {
                return None;
            };
            let cell = table.rows.get_mut(*row)?.cells.get_mut(*col)?;
            let full = cell.text.text();
            if !full.contains(&item.matched) {
                return None;
            }
            let replaced = full.replacen(&item.matched, suggestion, 1);
            let mut placed = false;
            for para in &mut cell.text.paragraphs {
                for run in &mut para.runs {
                    if !placed {
                        run.text = replaced.clone();
                        placed = true;
                    } else {
                        run.text.clear();
                    }
                }
            }
            if placed {
                Some(Command::ReplacePresentation(Box::new(next_pres)))
            } else {
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ibis_doc_model::{FlowDocument, FlowRun, FlowRunStyle};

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

        let ranuki = items.iter().find(|i| i.matched == "見れる").unwrap();
        let cmd = apply_proofread_suggestion(&pres, ranuki).unwrap();
        let Command::ReplacePresentation(updated) = cmd else {
            panic!("expected ReplacePresentation");
        };
        let next_items = extract_proofread_items(&updated);
        assert!(!next_items.iter().any(|i| i.matched == "見れる"));
    }
}
