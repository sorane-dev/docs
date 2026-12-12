// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork (contributed under the ibisOffice CLA, https://github.com/ibisjp/ibis-office/issues/246)
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Pure-Rust pre-export PII preflight and sanitization for Office documents
//! (`DOCX`, `XLSX`, `PPTX`) before external / academic / inter-hospital sharing.

use std::sync::Arc;

use ibis_doc_model::{Presentation, ShapeKind, SheetState};

/// Category of pre-export PII / hidden-data finding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PiiFindingKind {
    HiddenSlide,
    SpeakerNotes,
    SlideComment,
    HiddenWorksheet,
    SensitiveNumericPattern,
    /// Cloud / infrastructure identifier (AWS ARN, OCI OCID, Access Key ID, Azure Subscription).
    CloudIdentifierPattern,
    /// The comments of a document (a flowing one).
    DocumentComment,
}

/// One preflight finding detected in a [`Presentation`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PiiFinding {
    pub kind: PiiFindingKind,
    pub location: String,
    pub detail: String,
}

/// Result of [`inspect_presentation_pii`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PiiPreflightReport {
    pub findings: Vec<PiiFinding>,
    pub hidden_slides: usize,
    pub notes_count: usize,
    pub comments_count: usize,
    pub hidden_sheets: usize,
    pub sensitive_pattern_hits: usize,
    pub cloud_identifier_hits: usize,
}

impl PiiPreflightReport {
    pub fn is_clean(&self) -> bool {
        self.findings.is_empty()
    }
}

/// Summary of items removed by [`sanitize_presentation_pii`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PiiSanitizeSummary {
    pub removed_hidden_slides: usize,
    pub cleared_notes: usize,
    pub removed_comments: usize,
    pub removed_hidden_sheets: usize,
}

/// Inspect a [`Presentation`] locally for hidden slides, speaker notes,
/// comments, hidden worksheets, and 12-digit MyNumber / 8-digit insurer-like
/// numeric patterns in spreadsheet cells or slide text.
pub fn inspect_presentation_pii(presentation: &Presentation) -> PiiPreflightReport {
    let mut report = PiiPreflightReport::default();

    for (idx, slide) in presentation.slides.iter().enumerate() {
        let slide_no = idx + 1;
        if slide.hidden {
            report.hidden_slides += 1;
            report.findings.push(PiiFinding {
                kind: PiiFindingKind::HiddenSlide,
                location: crate::words::format("medical.pii.location.slide", &[("no", &slide_no)]),
                detail: crate::words::text("medical.pii.detail.hidden-slide"),
            });
        }
        if !slide.notes.trim().is_empty() {
            report.notes_count += 1;
            report.findings.push(PiiFinding {
                kind: PiiFindingKind::SpeakerNotes,
                location: crate::words::format("medical.pii.location.notes", &[("no", &slide_no)]),
                detail: crate::words::text("medical.pii.detail.notes"),
            });
        }
        if !slide.comments.is_empty() {
            report.comments_count += slide.comments.len();
            report.findings.push(PiiFinding {
                kind: PiiFindingKind::SlideComment,
                location: crate::words::format("medical.pii.location.comments", &[("no", &slide_no)]),
                detail: crate::words::plural("medical.pii.detail.comments", slide.comments.len() as u64, &[("count", &slide.comments.len())]),
            });
        }

        for shape in &slide.shapes {
            match &shape.kind {
                ShapeKind::Sheet(sheet) => {
                    for cell in &sheet.cells {
                        if let Some(reason) = detect_sensitive_text(&cell.text) {
                            report.sensitive_pattern_hits += 1;
                            report.findings.push(PiiFinding {
                                kind: PiiFindingKind::SensitiveNumericPattern,
                                location: crate::words::format("medical.pii.location.sheet-cell", &[("no", &slide_no), ("row", &(cell.row + 1)), ("column", &(cell.column + 1))]),
                                detail: reason,
                            });
                        }
                        if let Some(reason) = detect_cloud_identifier(&cell.text) {
                            report.cloud_identifier_hits += 1;
                            report.findings.push(PiiFinding {
                                kind: PiiFindingKind::CloudIdentifierPattern,
                                location: crate::words::format("medical.pii.location.sheet-cell", &[("no", &slide_no), ("row", &(cell.row + 1)), ("column", &(cell.column + 1))]),
                                detail: reason,
                            });
                        }
                    }
                }
                ShapeKind::TextBox(tb) => {
                    for p in &tb.paragraphs {
                        let txt: String = p.runs.iter().map(|r| r.text.as_str()).collect();
                        if let Some(reason) = detect_sensitive_text(&txt) {
                            report.sensitive_pattern_hits += 1;
                            report.findings.push(PiiFinding {
                                kind: PiiFindingKind::SensitiveNumericPattern,
                                location: crate::words::format("medical.pii.location.text", &[("no", &slide_no)]),
                                detail: reason,
                            });
                        }
                        if let Some(reason) = detect_cloud_identifier(&txt) {
                            report.cloud_identifier_hits += 1;
                            report.findings.push(PiiFinding {
                                kind: PiiFindingKind::CloudIdentifierPattern,
                                location: crate::words::format("medical.pii.location.text", &[("no", &slide_no)]),
                                detail: reason,
                            });
                        }
                    }
                }
                _ => {}
            }
        }
    }

    // A document: its comments, and the numbers of the text of its paragraphs (the body's, and its tables').
    if let Some(flow) = &presentation.flow {
        if !flow.comments.is_empty() {
            report.comments_count += flow.comments.len();
            report.findings.push(PiiFinding {
                kind: PiiFindingKind::DocumentComment,
                location: crate::words::text("medical.pii.location.document"),
                detail: crate::words::plural("medical.pii.detail.comments", flow.comments.len() as u64, &[("count", &flow.comments.len())]),
            });
        }
        let mut number = 0usize;
        let mut check = |p: &ibis_doc_model::FlowParagraph, report: &mut PiiPreflightReport| {
            number += 1;
            let text: String = p.runs.iter().filter_map(|r| if let ibis_doc_model::FlowRunKind::Text(t) = &r.kind { Some(t.as_str()) } else { None }).collect();
            if let Some(reason) = detect_sensitive_text(&text) {
                report.sensitive_pattern_hits += 1;
                report.findings.push(PiiFinding {
                    kind: PiiFindingKind::SensitiveNumericPattern,
                    location: crate::words::format("medical.pii.location.paragraph", &[("no", &number)]),
                    detail: reason,
                });
            }
            if let Some(reason) = detect_cloud_identifier(&text) {
                report.cloud_identifier_hits += 1;
                report.findings.push(PiiFinding {
                    kind: PiiFindingKind::CloudIdentifierPattern,
                    location: crate::words::format("medical.pii.location.paragraph", &[("no", &number)]),
                    detail: reason,
                });
            }
        };
        for block in &flow.body {
            match block {
                ibis_doc_model::Block::Paragraph(p) => check(p, &mut report),
                ibis_doc_model::Block::Table(t) => {
                    for row in &t.rows {
                        for cell in &row.cells {
                            for b in &cell.blocks {
                                if let ibis_doc_model::Block::Paragraph(p) = b {
                                    check(p, &mut report);
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    if let Some(wb) = &presentation.workbook {
        for sheet_ref in &wb.sheets {
            if sheet_ref.state != SheetState::Visible {
                report.hidden_sheets += 1;
                report.findings.push(PiiFinding {
                    kind: PiiFindingKind::HiddenWorksheet,
                    location: crate::words::format("medical.pii.location.hidden-sheet", &[("name", &sheet_ref.name)]),
                    detail: crate::words::text("medical.pii.detail.hidden-sheet"),
                });
            }
        }
    }

    report
}

/// Remove hidden slides, speaker notes, slide comments, and hidden worksheets
/// in memory before saving/sharing externally.
pub fn sanitize_presentation_pii(presentation: &mut Presentation) -> PiiSanitizeSummary {
    let mut summary = PiiSanitizeSummary::default();

    for slide in &mut presentation.slides {
        if !slide.notes.is_empty() {
            slide.notes.clear();
            summary.cleared_notes += 1;
        }
        if !slide.comments.is_empty() {
            summary.removed_comments += slide.comments.len();
            slide.comments.clear();
        }
    }

    let before_slides = presentation.slides.len();
    presentation.slides.retain(|s| !s.hidden);
    summary.removed_hidden_slides = before_slides - presentation.slides.len();

    if let Some(wb_arc) = presentation.workbook.as_mut() {
        let wb = Arc::make_mut(wb_arc);
        let before_sheets = wb.sheets.len();
        let removed_slide_ids: Vec<_> = wb
            .sheets
            .iter()
            .filter(|s| s.state != SheetState::Visible)
            .filter_map(|s| s.slide)
            .collect();
        wb.sheets.retain(|s| s.state == SheetState::Visible);
        summary.removed_hidden_sheets = before_sheets - wb.sheets.len();
        if !removed_slide_ids.is_empty() {
            presentation
                .slides
                .retain(|s| !removed_slide_ids.contains(&s.id));
        }
    }

    summary
}

/// What taking the leftovers out is, as commands (so it is one undo step on the screen): the same as [`sanitize_presentation_pii`] but for the comments of a flowing
/// document too. The summary says what the commands remove. Hidden slides are deleted unless that would leave none (a document keeps one page); hidden sheets go
/// through the workbook's own delete (which keeps one sheet shown).
pub fn plan_pii_sanitize(presentation: &Presentation) -> (Vec<ibis_doc_model::Command>, PiiSanitizeSummary) {
    use ibis_doc_model::{Command, SheetCommand};
    let mut summary = PiiSanitizeSummary::default();
    let mut commands = Vec::new();
    for slide in &presentation.slides {
        if !slide.notes.is_empty() {
            summary.cleared_notes += 1;
            commands.push(Command::SetNotes { slide: slide.id, notes: String::new() });
        }
        if !slide.comments.is_empty() {
            summary.removed_comments += slide.comments.len();
            commands.push(Command::SetComments { slide: slide.id, comments: Vec::new() });
        }
    }
    if let Some(flow) = &presentation.flow {
        if !flow.comments.is_empty() {
            summary.removed_comments += flow.comments.len();
            commands.push(Command::Flow(ibis_doc_model::FlowCommand::SetComments(Vec::new())));
        }
    }
    if let Some(wb) = &presentation.workbook {
        let shown = wb.sheets.iter().filter(|s| s.slide.is_some()).count();
        let hidden: Vec<_> = wb.sheets.iter().filter(|s| s.state != SheetState::Visible).filter_map(|s| s.slide).collect();
        let kept_visible = wb.sheets.iter().filter(|s| s.state == SheetState::Visible && s.slide.is_some()).count();
        if kept_visible > 0 && shown > 0 {
            for slide in hidden {
                summary.removed_hidden_sheets += 1;
                commands.push(Command::Sheet(SheetCommand::DeleteSheet { sheet: slide }));
            }
        }
    } else {
        let hidden: Vec<_> = presentation.slides.iter().filter(|s| s.hidden).map(|s| s.id).collect();
        if !hidden.is_empty() && hidden.len() < presentation.slides.len() {
            summary.removed_hidden_slides = hidden.len();
            commands.extend(hidden.into_iter().map(|slide| Command::DeleteSlide { slide }));
        }
    }
    (commands, summary)
}

fn detect_sensitive_text(text: &str) -> Option<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    let digits_only: String = trimmed.chars().filter(|c| c.is_ascii_digit()).collect();
    if digits_only.len() == 12 && trimmed.chars().all(|c| c.is_ascii_digit() || c == '-') {
        return Some(crate::words::text("medical.pii.detail.personal-number"));
    }
    if (trimmed.contains("患者ID") || trimmed.contains("被保険者番号"))
        && digits_only.len() >= 6
    {
        return Some(crate::words::text("medical.pii.detail.patient-id"));
    }
    None
}

fn detect_cloud_identifier(text: &str) -> Option<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.contains("arn:aws:") {
        return Some("AWS ARN identifier detected".to_string());
    }
    if trimmed.contains("ocid1.") {
        return Some("OCI OCID identifier detected".to_string());
    }
    if let Some(pos) = trimmed.find("AKIA") {
        let rest = &trimmed[pos + 4..];
        if rest.len() >= 16 && rest[..16].chars().all(|c| c.is_ascii_alphanumeric()) {
            return Some("AWS Access Key ID pattern detected".to_string());
        }
    }
    if let Some(pos) = trimmed.find("subscriptions/") {
        let rest = &trimmed[pos + "subscriptions/".len()..];
        let seg: String = rest
            .chars()
            .take_while(|c| c.is_ascii_hexdigit() || *c == '-')
            .collect();
        if seg.len() >= 32 && seg.contains('-') {
            return Some("Azure subscription ID pattern detected".to_string());
        }
    }
    None
}

/// Validate a submission file name and byte size against common e-Gov / municipal
/// electronic filing constraints.
pub fn inspect_egov_submission_package(
    file_name: &str,
    byte_size: usize,
    max_bytes: usize,
) -> Vec<String> {
    let mut issues = Vec::new();
    let trimmed = file_name.trim();
    if trimmed.is_empty() {
        issues.push("Submission file name must not be empty.".to_string());
    } else if trimmed.chars().count() > 120 {
        issues.push(format!(
            "Submission file name exceeds 120 characters ({} chars).",
            trimmed.chars().count()
        ));
    }
    const FORBIDDEN: &[char] = &['\\', '/', ':', '*', '?', '"', '<', '>', '|', '#', '%'];
    let found_forbidden: Vec<char> = trimmed
        .chars()
        .filter(|c| FORBIDDEN.contains(c))
        .collect();
    if !found_forbidden.is_empty() {
        issues.push(format!(
            "Submission file name contains forbidden characters: {}",
            found_forbidden.iter().collect::<String>()
        ));
    }
    if byte_size > max_bytes {
        issues.push(format!(
            "Submission size ({byte_size} bytes) exceeds limit ({max_bytes} bytes)."
        ));
    }
    issues
}

/// One item in the unified pre-submission administrative/cloud preflight checklist.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SubmissionChecklistItem {
    pub category: &'static str,
    pub passed: bool,
    pub detail: String,
}

/// Run a unified pre-submission check covering PII/hidden data, cloud
/// identifiers, e-Gov filename/size limits, embedded fonts, and signature/VC state.
pub fn build_submission_preflight_checklist(
    presentation: &Presentation,
    file_name: &str,
    byte_size: usize,
    max_bytes: usize,
    has_signature_or_vc: bool,
) -> Vec<SubmissionChecklistItem> {
    let report = inspect_presentation_pii(presentation);
    let pii_issue_count = report.hidden_slides
        + report.notes_count
        + report.comments_count
        + report.hidden_sheets
        + report.sensitive_pattern_hits;
    let egov_issues = inspect_egov_submission_package(file_name, byte_size, max_bytes);

    vec![
        SubmissionChecklistItem {
            category: "PII / 隠しデータ",
            passed: pii_issue_count == 0,
            detail: if pii_issue_count == 0 {
                "非表示スライド・ノート・コメント・個人情報パターンは検出されませんでした。".to_string()
            } else {
                format!("{pii_issue_count} 件の個人情報・非表示データを検出しました。")
            },
        },
        SubmissionChecklistItem {
            category: "クラウド識別子",
            passed: report.cloud_identifier_hits == 0,
            detail: if report.cloud_identifier_hits == 0 {
                "ARN / OCID / Access Key / Subscription ID は検出されませんでした。".to_string()
            } else {
                format!("{} 件のクラウド識別子を検出しました。", report.cloud_identifier_hits)
            },
        },
        SubmissionChecklistItem {
            category: "e-Gov / 電子申請制約",
            passed: egov_issues.is_empty(),
            detail: if egov_issues.is_empty() {
                format!("ファイル名・サイズ（{byte_size} bytes）は制約内です。")
            } else {
                egov_issues.join(" / ")
            },
        },
        SubmissionChecklistItem {
            category: "フォント埋め込み",
            passed: !presentation.fonts.is_empty(),
            detail: if presentation.fonts.is_empty() {
                "埋め込みフォントはありません（PDF出力時は環境依存文字・外字に注意してください）。".to_string()
            } else {
                format!("{} 種類のフォントが埋め込まれています。", presentation.fonts.len())
            },
        },
        SubmissionChecklistItem {
            category: "電子署名 / VC",
            passed: has_signature_or_vc,
            detail: if has_signature_or_vc {
                "署名または検証可能資格情報（VC）が付与されています。".to_string()
            } else {
                "未署名（提出要件に応じて JPKI / PAdES / VC 付与を検討してください）。".to_string()
            },
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inspects_and_sanitizes_hidden_slides_notes_and_pii_patterns() {
        let blank = crate::blank::blank_file(crate::Kind::Presentation).unwrap();
        let mut opened = crate::save::open(blank).unwrap();

        // Add notes and a hidden slide
        opened.presentation.slides[0].notes = "患者ID: 12345678".to_string();
        let mut hidden_slide = ibis_doc_model::Slide::new(opened.presentation.new_slide_id());
        hidden_slide.hidden = true;
        opened.presentation.slides.push(hidden_slide);

        let report = inspect_presentation_pii(&opened.presentation);
        assert!(!report.is_clean());
        assert_eq!(report.hidden_slides, 1);
        assert_eq!(report.notes_count, 1);

        let summary = sanitize_presentation_pii(&mut opened.presentation);
        assert_eq!(summary.removed_hidden_slides, 1);
        assert_eq!(summary.cleared_notes, 1);

        let after = inspect_presentation_pii(&opened.presentation);
        assert!(after.is_clean());
    }

    #[test]
    fn detects_cloud_identifiers_in_presentation_text() {
        let blank = crate::blank::blank_file(crate::Kind::Presentation).unwrap();
        let mut opened = crate::save::open(blank).unwrap();
        let slide = &mut opened.presentation.slides[0];
        let tb = ibis_doc_model::TextBody::plain(
            "arn:aws:iam::123456789012:role/Admin ocid1.vcn.oc1.ap-tokyo-1.aaaa AKIAIOSFODNN7EXAMPLE subscriptions/00000000-0000-0000-0000-000000000001",
            ibis_doc_model::TextStyle::default(),
        );
        slide.shapes.push(ibis_doc_model::Shape::new(
            ibis_doc_model::ShapeId(99),
            ibis_doc_model::EmuRect {
                x: 0,
                y: 0,
                width: 1000,
                height: 1000,
            },
            ibis_doc_model::ShapeKind::TextBox(tb),
        ));

        let report = inspect_presentation_pii(&opened.presentation);
        assert!(!report.is_clean());
        assert_eq!(report.cloud_identifier_hits, 1);
        assert!(report
            .findings
            .iter()
            .any(|f| f.kind == PiiFindingKind::CloudIdentifierPattern));
    }

    #[test]
    fn validates_egov_submission_package_constraints() {
        assert!(inspect_egov_submission_package("application_2026.pdf", 1024, 10_000).is_empty());

        let empty_issues = inspect_egov_submission_package("   ", 100, 1000);
        assert_eq!(empty_issues.len(), 1);

        let bad_issues = inspect_egov_submission_package("bad:name%file?.pdf", 20_000, 10_000);
        assert_eq!(bad_issues.len(), 2);

        let long_name = format!("{}.pdf", "a".repeat(120));
        let long_issues = inspect_egov_submission_package(&long_name, 100, 1000);
        assert_eq!(long_issues.len(), 1);
    }

    #[test]
    fn builds_unified_submission_preflight_checklist() {
        let blank = crate::blank::blank_file(crate::Kind::Presentation).unwrap();
        let mut opened = crate::save::open(blank).unwrap();
        opened.presentation.slides[0].notes = "arn:aws:s3:::gov-bucket".to_string();

        let items = build_submission_preflight_checklist(
            &opened.presentation,
            "submission_2026.pdf",
            2048,
            10 * 1024 * 1024,
            false,
        );
        assert_eq!(items.len(), 5);
        assert!(!items[0].passed); // PII / hidden data (speaker notes)
        assert!(items[1].passed);  // Cloud identifiers (notes are not scanned as body)
        assert!(items[2].passed);  // e-Gov package constraints
        assert!(!items[3].passed); // Embedded fonts (none)
        assert!(!items[4].passed); // Signature / VC (false)
    }
}
