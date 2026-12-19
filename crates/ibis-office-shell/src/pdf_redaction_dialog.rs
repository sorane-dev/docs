// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Interactive modal dialog for Freedom of Information (情報公開) PDF redaction
//! supporting both Desktop (native) and Web/WASM (`docs.sorane.dev`, 100% browser-local
//! zero-upload execution):
//! - Statutory & municipal ordinance reason-code profiles (`jp-national-foi`,
//!   `jp-appi`, `tokyo-foi`, `generic`, plus workspace `.sorane/foi-reasons.yaml`).
//! - PII preset & keyword scanning, interactive on-page red-box drag drawing,
//!   and per-candidate clickable statutory reason-code cycling.
//! - Editable privacy-safe draft projects (`.sorane-redact.json`) with SHA-256 verification.
//! - Non-destructive translucent crimson approval review preview PDFs.
//! - Independent pre-disclosure FOI readiness inspection (`inspect_foi_readiness`).
//! - Official Non-Disclosure Schedule export (`.csv` UTF-8 BOM + `.xlsx`).
//! - Desktop folder batch redaction (`open_pdf_batch_redaction`).

use std::cell::RefCell;
#[cfg(not(target_family = "wasm"))]
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::component::input::InputState;
use gpui_kit::component::{Sizable as _, h_flex, v_flex};
use gpui_kit::*;
use ibis_formats::classification_taxonomy::{ClassificationTaxonomy, strip_filename_prefix};
#[cfg(any(target_family = "wasm", test))]
use ibis_formats::foi_workflow::BatchRedactionOutput;
use ibis_formats::foi_workflow::{
    BatchRedactionConfig, FoiLawProfile, FoiProjectEntry, FoiRedactionProject,
    build_foi_schedule_xlsx, build_schedule_rows, execute_batch_pdf_redaction,
    render_foi_schedule_csv, render_foi_schedule_markdown, sha256_hex,
};
use ibis_formats::pdf_redaction::{
    decode_pdf_image_for_redaction, generate_foi_review_preview_pdf, stamp_redaction_reason_labels,
};
use ibis_formats::sensitivity::{RemoveLabelOptions, remove_classification_label};
use ibis_pdf::PdfContainer;
use ibis_pdf::page_ops::RedactionBox;
use ibis_pdf::redaction::{
    CandidateSearchOptions, LeakCheckReport, PiiPreset, RedactionOptions, RedactionRegion,
    RedactionReport, default_reason_label, find_pdf_redaction_candidates, inspect_foi_readiness,
    redact_pdf_bytes, scan_text_for_candidates, top_down_rect_to_pdf_user_space,
};

use super::chrome;
use super::editor::BaseEditor;
use super::i18n::{format as tformat, text};
use super::palette::rgb;
use crate::format::with_format;

const MEMORY_KEY: &str = "pdf_redaction.dialog";

const ALL_PRESET_ITEMS: &[(PiiPreset, &str)] = &[
    (PiiPreset::MyNumber, "shell.pdf-redact.preset.my-number"),
    (PiiPreset::Phone, "shell.pdf-redact.preset.phone"),
    (PiiPreset::Email, "shell.pdf-redact.preset.email"),
    (PiiPreset::PostalCode, "shell.pdf-redact.preset.postal"),
    (PiiPreset::BankAccount, "shell.pdf-redact.preset.bank"),
    (PiiPreset::CorporateNumber, "shell.pdf-redact.preset.corp"),
    (PiiPreset::NameAddressField, "shell.pdf-redact.preset.name"),
];

/// Live canvas preview box for the PDF viewer (`ibis-office-pdf`).
#[derive(Clone, Debug)]
pub struct PdfRedactionOverlayBox {
    pub page_0based: usize,
    /// PDF user-space rectangle (convert to top-down scene space via `pdf_rect_to_scene_rect`).
    pub pdf_rect: ibis_pdf::PdfRect,
    pub selected: bool,
    pub manual: bool,
}

/// UI-level candidate row used by the FOI PDF redaction dialog.
#[derive(Clone, Debug)]
pub(crate) struct FoiCandidate {
    pub page_1based: usize,
    pub rect: ibis_pdf::PdfRect,
    pub matched_text: String,
    pub category: String,
    pub suggested_reason: String,
    pub context: String,
}

#[derive(Clone, Debug)]
struct CandidateItem {
    candidate: FoiCandidate,
    selected: bool,
}

pub(crate) struct PdfRedactionDialogState {
    pdf_bytes: Vec<u8>,
    source_is_pdf: bool,
    profiles: Vec<FoiLawProfile>,
    active_profile_idx: usize,
    selected_presets: Vec<PiiPreset>,
    queries_input: Entity<InputState>,
    reason_input: Entity<InputState>,
    candidates: Vec<CandidateItem>,
    scan_error: Option<String>,
    stamp_reason_labels: bool,
    redact_form_xobjects: bool,
    redact_images: bool,
    strip_classification_label: bool,
    write_audit_json: bool,
    write_schedule: bool,
    draw_mode: bool,
    drag_preview: Option<(usize, ibis_pdf::PdfRect)>,
    sidebar: bool,
}

impl PdfRedactionDialogState {
    fn active_profile(&self) -> FoiLawProfile {
        self.profiles
            .get(self.active_profile_idx)
            .cloned()
            .unwrap_or_else(FoiLawProfile::jp_national_foi)
    }
}

type Shared = Rc<RefCell<PdfRedactionDialogState>>;

fn scan_foi_candidates(
    pdf_bytes: &[u8],
    queries: &[String],
    presets: &[PiiPreset],
) -> Result<Vec<FoiCandidate>, String> {
    let opts = CandidateSearchOptions {
        presets: presets.to_vec(),
        custom_phrases: queries.to_vec(),
        ..Default::default()
    };
    let found = find_pdf_redaction_candidates(pdf_bytes, &opts).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for cand in found {
        let page_1based = cand.page_index + 1;
        let category = cand.kind.as_str().to_string();
        let reason = default_reason_label(cand.kind, "ja").to_string();
        for rect in cand.rects {
            out.push(FoiCandidate {
                page_1based,
                rect,
                matched_text: cand.matched_text.clone(),
                category: category.clone(),
                suggested_reason: reason.clone(),
                context: format!(
                    "P.{page_1based} ({:.0}, {:.0})–({:.0}, {:.0})",
                    rect.x0, rect.y0, rect.x1, rect.y1
                ),
            });
        }
    }
    Ok(out)
}

fn scan_ocr_page_candidates(
    page_info: &ibis_pdf::PageInfo,
    text_index: &ibis_pdf::scene::PageTextIndex,
    queries: &[String],
    presets: &[PiiPreset],
) -> Vec<FoiCandidate> {
    let text: String = text_index.chars.iter().map(|c| c.ch).collect();
    let matches = scan_text_for_candidates(&text, presets, queries);
    let page_1based = page_info.index + 1;
    let mut out = Vec::new();
    for m in matches {
        let slice = &text_index.chars[m.char_start.min(text_index.chars.len())..m.char_end.min(text_index.chars.len())];
        let Some(first) = slice.first() else {
            continue;
        };
        let mut union = first.rect_pt;
        for ch in &slice[1..] {
            union.x0 = union.x0.min(ch.rect_pt.x0);
            union.y0 = union.y0.min(ch.rect_pt.y0);
            union.x1 = union.x1.max(ch.rect_pt.x1);
            union.y1 = union.y1.max(ch.rect_pt.y1);
        }
        let pdf_rect = top_down_rect_to_pdf_user_space(union, page_info);
        out.push(FoiCandidate {
            page_1based,
            rect: pdf_rect,
            matched_text: m.matched_text,
            category: m.kind.as_str().to_string(),
            suggested_reason: default_reason_label(m.kind, "ja").to_string(),
            context: format!(
                "P.{page_1based} OCR ({:.0}, {:.0})–({:.0}, {:.0})",
                pdf_rect.x0, pdf_rect.y0, pdf_rect.x1, pdf_rect.y1
            ),
        });
    }
    out
}

/// Parse comma / Japanese-comma / newline separated redaction keywords.
pub(crate) fn parse_query_list(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    for part in raw.split([',', '、', ';', '；', '\n', '\r']) {
        let trimmed = part.trim();
        if !trimmed.is_empty() && !out.iter().any(|existing| existing == trimmed) {
            out.push(trimmed.to_string());
        }
    }
    out
}

fn strip_document_extension(name: &str) -> &str {
    const KNOWN_EXTS: &[&str] = &[
        "pdf", "docx", "doc", "xlsx", "xls", "pptx", "ppt", "odt", "ods", "odp", "jtd", "jtt",
        "md", "markdown", "rtf", "txt", "csv", "tsv", "html", "htm", "xml", "drawio", "svg",
    ];
    if let Some((stem, ext)) = name.rsplit_once('.')
        && !stem.is_empty()
        && KNOWN_EXTS.iter().any(|known| ext.eq_ignore_ascii_case(known))
    {
        return stem;
    }
    name
}

/// Suggest an output filename for a redacted disclosure copy (e.g. `計画-redacted.pdf`).
pub(crate) fn suggest_redacted_pdf_name(current_name: &str, strip_classification: bool) -> String {
    let base = if strip_classification {
        strip_filename_prefix(current_name, &ClassificationTaxonomy::builtin_default())
    } else {
        current_name.to_string()
    };
    let stem = strip_document_extension(&base);
    format!("{stem}-redacted.pdf")
}

fn suggest_companion_name(current_name: &str, suffix: &str) -> String {
    let stem = strip_document_extension(current_name);
    format!("{stem}{suffix}")
}

pub(crate) struct FoiRedactionRequest<'a> {
    pub pdf_bytes: &'a [u8],
    pub source_filename: &'a str,
    pub output_filename: &'a str,
    pub law_profile_id: &'a str,
    pub selected_candidates: &'a [FoiCandidate],
    pub default_reason_override: Option<&'a str>,
    pub stamp_reason_labels: bool,
    #[cfg_attr(not(test), allow(dead_code))]
    pub redact_form_xobjects: bool,
    pub redact_images: bool,
    pub strip_classification_label: bool,
    pub created_unix: i64,
}

pub(crate) struct FoiRedactionOutput {
    pub pdf_bytes: Vec<u8>,
    #[cfg_attr(not(test), allow(dead_code))]
    pub report: RedactionReport,
    pub boxes_applied: usize,
    #[cfg_attr(not(test), allow(dead_code))]
    pub leak_check: LeakCheckReport,
    #[cfg_attr(not(test), allow(dead_code))]
    pub reason_labels_applied: usize,
    pub audit_json: serde_json::Value,
}

/// Execute the full FOI PDF redaction pipeline with mandatory post-redaction
/// zero-leak verification and privacy-safe audit certificate generation.
pub(crate) fn execute_foi_redaction_pipeline(
    req: &FoiRedactionRequest<'_>,
) -> Result<FoiRedactionOutput, String> {
    if req.selected_candidates.is_empty() {
        return Err("at least one redaction candidate must be selected".to_string());
    }

    let source_sha256 = sha256_hex(req.pdf_bytes);
    let mut working = req.pdf_bytes.to_vec();
    let mut classification_stripped = false;

    if req.strip_classification_label {
        let mut strip_opts = RemoveLabelOptions::default();
        strip_opts.allow_confidential = true;
        strip_opts.sanitize = false;
        let (cleaned, rep) =
            remove_classification_label(&working, Some(req.source_filename), &strip_opts)?;
        working = cleaned;
        classification_stripped = rep.classification_removed;
    }

    let mut regions = Vec::with_capacity(req.selected_candidates.len());
    let mut labeled_boxes = Vec::new();
    let mut forbidden_queries: Vec<String> = Vec::new();
    let mut audit_entries = Vec::with_capacity(req.selected_candidates.len());

    let reason_override = req
        .default_reason_override
        .map(str::trim)
        .filter(|s| !s.is_empty());

    for cand in req.selected_candidates {
        let rbox = RedactionBox {
            page_1based: cand.page_1based,
            rect: cand.rect,
        };
        if cand.category != "manual"
            && !cand.matched_text.is_empty()
            && !forbidden_queries.iter().any(|q| q == &cand.matched_text)
        {
            forbidden_queries.push(cand.matched_text.clone());
        }
        let reason = if req.stamp_reason_labels {
            let lbl = reason_override
                .map(str::to_string)
                .unwrap_or_else(|| cand.suggested_reason.clone());
            if !lbl.is_empty() {
                labeled_boxes.push((rbox, lbl.clone()));
                Some(lbl)
            } else {
                None
            }
        } else {
            None
        };
        audit_entries.push(serde_json::json!({
            "page": rbox.page_1based,
            "rect": {
                "x0": (rbox.rect.x0 * 100.0).round() / 100.0,
                "y0": (rbox.rect.y0 * 100.0).round() / 100.0,
                "x1": (rbox.rect.x1 * 100.0).round() / 100.0,
                "y1": (rbox.rect.y1 * 100.0).round() / 100.0,
            },
            "category": cand.category,
            "reason": reason,
        }));
        regions.push(RedactionRegion {
            page_index: cand.page_1based.saturating_sub(1),
            rect: cand.rect,
            reason_label: None,
        });
    }

    let boxes_applied = regions.len();
    let opts = RedactionOptions {
        regions,
        forbidden_phrases: forbidden_queries,
        strip_hidden_data: true,
        custom_image_decoder: if req.redact_images {
            Some(Arc::new(|_dict, raw| Ok(decode_pdf_image_for_redaction(raw))))
        } else {
            None
        },
        ..Default::default()
    };

    let out = redact_pdf_bytes(&working, &opts).map_err(|e| e.to_string())?;
    let mut redacted = out.bytes;
    let report = out.report;
    let leak_check = report.leak_check.clone();
    if !leak_check.is_clean() {
        return Err(format!(
            "post-redaction leak verification failed (findings: {})",
            leak_check.findings.len()
        ));
    }

    let reason_labels_applied = if !labeled_boxes.is_empty() {
        redacted = stamp_redaction_reason_labels(&redacted, &labeled_boxes)?;
        labeled_boxes.len()
    } else {
        0
    };

    let output_sha256 = sha256_hex(&redacted);
    let audit_json = serde_json::json!({
        "schema": "sorane.docs.pdf_redaction_audit.v1",
        "created_unix": req.created_unix,
        "law_profile": req.law_profile_id,
        "source_filename": req.source_filename,
        "source_sha256": source_sha256,
        "output_filename": req.output_filename,
        "output_sha256": output_sha256,
        "redacted_pages": report.pages_redacted,
        "removed_glyphs": report.glyphs_removed,
        "removed_annots": report.annotations_removed,
        "removed_vector_paths": report.vectors_redacted,
        "redacted_form_xobjects": report.forms_redacted,
        "redacted_images": report.images_redacted,
        "boxes_applied": boxes_applied,
        "reason_labels_applied": reason_labels_applied,
        "strip_metadata": true,
        "classification_stripped": classification_stripped,
        "verification": {
            "verified_zero_leak": leak_check.is_clean(),
            "metadata_stripped": true,
            "pages_verified": report.pages_redacted,
        },
        "entries": audit_entries,
    });

    Ok(FoiRedactionOutput {
        pdf_bytes: redacted,
        report,
        boxes_applied,
        leak_check,
        reason_labels_applied,
        audit_json,
    })
}

fn category_display_label(category: &str) -> SharedString {
    match category {
        "my_number" => text("shell.pdf-redact.preset.my-number"),
        "phone" => text("shell.pdf-redact.preset.phone"),
        "email" => text("shell.pdf-redact.preset.email"),
        "postal_code" => text("shell.pdf-redact.preset.postal"),
        "bank_account" => text("shell.pdf-redact.preset.bank"),
        "corporate_number" => text("shell.pdf-redact.preset.corp"),
        "name_address_field" | "jp_name_field" => text("shell.pdf-redact.preset.name"),
        "jp_address_field" => text("shell.pdf-redact.preset.address"),
        "manual" | "manual_rect" => text("shell.pdf-redact.category.manual"),
        _ => text("shell.pdf-redact.category.query"),
    }
}

fn apply_profile_reasons(candidates: &mut [CandidateItem], profile: &FoiLawProfile) {
    for item in candidates {
        item.candidate.suggested_reason = profile
            .reason_for_category(&item.candidate.category)
            .to_string();
    }
}

impl BaseEditor {
    /// Whether the redaction modal dialog itself is currently displayed (false while
    /// the user temporarily steps onto the PDF canvas in draw mode).
    pub(crate) fn pdf_redaction_dialog_is_open(&self) -> bool {
        self.pdf_redaction_dialog_state()
            .is_some_and(|st| !st.borrow().draw_mode)
    }

    /// Whether interactive on-page rectangle drawing mode is active for PDF redaction.
    pub fn pdf_redaction_draw_mode(&self) -> bool {
        self.pdf_redaction_dialog_state()
            .is_some_and(|st| st.borrow().draw_mode)
    }

    /// Whether any PDF redaction session (modal or on-page draw mode) is active.
    pub fn pdf_redaction_session_active(&self) -> bool {
        self.pdf_redaction_dialog_state().is_some()
    }

    /// Toggle on-page drag-to-redact mode without losing scanned or manual candidates.
    pub fn pdf_redaction_set_draw_mode(
        &mut self,
        active: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(st) = self.pdf_redaction_dialog_state() else {
            return;
        };
        {
            let mut s = st.borrow_mut();
            s.draw_mode = active;
            s.drag_preview = None;
        }
        if active {
            self.dialog = Default::default();
            self.focus_handle.focus(window, cx);
        } else {
            self.sidebar_open = true;
            self.dialog = Default::default();
        }
        cx.notify();
    }

    /// Current redaction boxes to highlight over the PDF canvas.
    pub fn pdf_redaction_overlay_boxes(&self) -> Vec<PdfRedactionOverlayBox> {
        let Some(st) = self.pdf_redaction_dialog_state() else {
            return Vec::new();
        };
        st.borrow()
            .candidates
            .iter()
            .map(|item| PdfRedactionOverlayBox {
                page_0based: item.candidate.page_1based.saturating_sub(1),
                pdf_rect: item.candidate.rect,
                selected: item.selected,
                manual: item.candidate.category == "manual",
            })
            .collect()
    }

    /// Live rubber-band rectangle (top-down scene coords) while dragging on a PDF page.
    pub fn pdf_redaction_drag_preview(&self) -> Option<(usize, ibis_pdf::PdfRect)> {
        self.pdf_redaction_dialog_state()
            .and_then(|st| st.borrow().drag_preview)
    }

    /// Update the live rubber-band drag rectangle on the PDF canvas.
    pub fn pdf_redaction_set_drag_preview(
        &mut self,
        preview: Option<(usize, ibis_pdf::PdfRect)>,
        cx: &mut Context<Self>,
    ) {
        let Some(st) = self.pdf_redaction_dialog_state() else {
            return;
        };
        st.borrow_mut().drag_preview = preview;
        cx.notify();
    }

    /// Commit a user-dragged rectangle (in top-down scene coordinates) as a manual
    /// redaction candidate on `page_info`. Returns `true` if added.
    pub fn pdf_redaction_add_manual_box(
        &mut self,
        page_info: &ibis_pdf::PageInfo,
        scene_rect: ibis_pdf::PdfRect,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(st) = self.pdf_redaction_dialog_state() else {
            return false;
        };
        let norm = ibis_pdf::PdfRect {
            x0: scene_rect.x0.min(scene_rect.x1).max(0.0),
            y0: scene_rect.y0.min(scene_rect.y1).max(0.0),
            x1: scene_rect
                .x0
                .max(scene_rect.x1)
                .min(page_info.crop_box.width()),
            y1: scene_rect
                .y0
                .max(scene_rect.y1)
                .min(page_info.crop_box.height()),
        };
        if norm.width() < 4.0 || norm.height() < 4.0 {
            st.borrow_mut().drag_preview = None;
            cx.notify();
            return false;
        }
        let pdf_rect = top_down_rect_to_pdf_user_space(norm, page_info);
        let page_1 = page_info.index + 1;
        let label = format!("{:.0}×{:.0} pt", norm.width(), norm.height());
        let ctx = format!(
            "P.{page_1} ({:.0}, {:.0})–({:.0}, {:.0})",
            norm.x0, norm.y0, norm.x1, norm.y1
        );
        {
            let mut s = st.borrow_mut();
            let manual_reason = s.active_profile().default_manual_reason;
            s.drag_preview = None;
            s.candidates.push(CandidateItem {
                candidate: FoiCandidate {
                    page_1based: page_1,
                    rect: pdf_rect,
                    matched_text: label,
                    category: "manual".to_string(),
                    suggested_reason: manual_reason,
                    context: ctx,
                },
                selected: true,
            });
        }
        cx.notify();
        true
    }

    /// Scan an OCR-produced [`PageTextIndex`] using the active PII presets and custom
    /// queries, merging any newly detected candidates without duplicating existing boxes.
    pub fn pdf_redaction_ingest_ocr_page(
        &mut self,
        page_info: &ibis_pdf::PageInfo,
        text_index: &ibis_pdf::scene::PageTextIndex,
        cx: &mut Context<Self>,
    ) -> usize {
        let Some(st) = self.pdf_redaction_dialog_state() else {
            return 0;
        };
        let (presets, queries, profile) = {
            let s = st.borrow();
            let raw_q = s.queries_input.read(cx).value().to_string();
            (
                s.selected_presets.clone(),
                parse_query_list(&raw_q),
                s.active_profile(),
            )
        };
        let found = scan_ocr_page_candidates(page_info, text_index, &queries, &presets);
        let mut added = 0usize;
        {
            let mut s = st.borrow_mut();
            for mut cand in found {
                let dup = s.candidates.iter().any(|existing| {
                    existing.candidate.page_1based == cand.page_1based
                        && (existing.candidate.rect.x0 - cand.rect.x0).abs() < 2.0
                        && (existing.candidate.rect.y0 - cand.rect.y0).abs() < 2.0
                        && (existing.candidate.rect.x1 - cand.rect.x1).abs() < 2.0
                        && (existing.candidate.rect.y1 - cand.rect.y1).abs() < 2.0
                });
                if !dup {
                    cand.suggested_reason = profile.reason_for_category(&cand.category).to_string();
                    s.candidates.push(CandidateItem {
                        candidate: cand,
                        selected: true,
                    });
                    added += 1;
                }
            }
        }
        if added > 0 {
            cx.notify();
        }
        added
    }

    /// Return `(selected_count, manual_count)` for the floating on-page drawing bar.
    pub fn pdf_redaction_selected_counts(&self) -> (usize, usize) {
        let Some(st) = self.pdf_redaction_dialog_state() else {
            return (0, 0);
        };
        let s = st.borrow();
        let sel = s.candidates.iter().filter(|c| c.selected).count();
        let manual = s
            .candidates
            .iter()
            .filter(|c| c.candidate.category == "manual")
            .count();
        (sel, manual)
    }

    /// Abort the entire PDF redaction session (both modal and on-page draw mode).
    pub fn pdf_redaction_discard_session(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_pdf_redaction_dialog(window, cx);
    }

    fn pdf_redaction_dialog_state(&self) -> Option<Shared> {
        self.document_memory
            .get::<Option<Shared>>(MEMORY_KEY)
            .flatten()
    }

    /// Open the interactive FOI PDF redaction modal dialog for the currently open PDF
    /// or Office document (auto-converting `.docx`/`.xlsx`/`.pptx`/`.jtd`/`.md` to PDF
    /// in one step on both Desktop and Web/WASM).
    pub fn open_pdf_redaction_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.has_document {
            return;
        }
        if self.pdf_redaction_dialog_state().is_some() {
            self.pdf_redaction_set_draw_mode(false, window, cx);
            return;
        }
        if let Some(pdf_bytes) = self.presentation().pdf_bytes.as_deref().map(|b| b.to_vec()) {
            self.open_pdf_redaction_dialog_with_bytes(pdf_bytes, true, window, cx);
            return;
        }

        // One-step Office document -> PDF -> FOI redaction bridge.
        self.commit_pending_edit(window, cx);
        with_format!(self, prepare_print_or_export(self, cx));
        let closed = self.closed;

        #[cfg(not(target_family = "wasm"))]
        {
            let tmp_pdf = ibis_doc_model::app_temp::app_temp_dir().join(format!(
                "ibisoffice-foi-src-{}-{}.pdf",
                std::process::id(),
                crate::clock::unix_millis(),
            ));
            let job = match self.write_pdf(tmp_pdf.clone()) {
                Ok(job) => job,
                Err(err) => {
                    self.show_alert(text("shell.pdf-redact.title"), err.into(), cx);
                    return;
                }
            };
            self.report(Ok(text("_shell.exporting-to-pdf").to_string()), cx);
            let task = cx.background_executor().spawn(async move {
                let res = job().and_then(|made_path| {
                    let bytes = std::fs::read(&made_path).map_err(|e| e.to_string());
                    let _ = std::fs::remove_file(&made_path);
                    bytes
                });
                let _ = std::fs::remove_file(&tmp_pdf);
                res
            });
            cx.spawn_in(window, async move |this, cx| {
                let result = task.await;
                let _ = this.update_in(cx, |this, window, cx| {
                    if this.closed != closed {
                        return;
                    }
                    match result {
                        Ok(bytes) => {
                            this.open_pdf_redaction_dialog_with_bytes(bytes, false, window, cx);
                        }
                        Err(err) => {
                            this.show_alert(text("shell.pdf-redact.title"), err.into(), cx);
                        }
                    }
                });
            })
            .detach();
        }

        #[cfg(target_family = "wasm")]
        {
            let job = match with_format!(self, pdf_job(self, false)) {
                Ok(job) => job,
                Err(err) => {
                    self.show_alert(text("shell.pdf-redact.title"), err.into(), cx);
                    return;
                }
            };
            let extra = with_format!(self, export_args(self));
            let (stem, ext) = self.name_parts();
            let file_name = format!("{stem}.{ext}");
            crate::web::local_fonts_start();
            let made: crate::web_pdf::PdfFuture = crate::app_hooks::web_pdf(job, file_name, extra);
            self.report(Ok(text("shell.web-pdf.making").to_string()), cx);
            cx.spawn_in(window, async move |this, cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(50))
                    .await;
                let result = made.await;
                let _ = this.update_in(cx, |this, window, cx| {
                    if this.closed != closed {
                        return;
                    }
                    match result {
                        Ok(web_pdf) => {
                            this.open_pdf_redaction_dialog_with_bytes(
                                web_pdf.bytes,
                                false,
                                window,
                                cx,
                            );
                        }
                        Err(err) => {
                            this.show_alert(text("shell.pdf-redact.title"), err.into(), cx);
                        }
                    }
                });
            })
            .detach();
        }
    }

    fn open_pdf_redaction_dialog_with_bytes(
        &mut self,
        raw_pdf_bytes: Vec<u8>,
        source_is_pdf: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let unlock_pw = self.protection_password.as_deref().unwrap_or("");

        let pdf_bytes = match PdfContainer::decrypt_to_unencrypted(&raw_pdf_bytes, unlock_pw) {
            Ok(unlocked) => unlocked,
            Err(err) => {
                self.show_alert(text("shell.pdf-redact.title"), err.to_string().into(), cx);
                return;
            }
        };

        self.end_text_edit(window, cx);
        if self.dialog.active {
            self.close_dialog(window, cx);
        }

        #[allow(unused_mut)]
        let mut profiles = FoiLawProfile::all_builtins();
        #[allow(unused_mut)]
        let mut active_profile_idx = 0usize;
        #[cfg(not(target_family = "wasm"))]
        if let Some(ref p) = self.path
            && let Some((_, custom)) = FoiLawProfile::discover_for_dir(p)
        {
            if let Some(pos) = profiles.iter().position(|existing| existing.id == custom.id) {
                profiles[pos] = custom;
                active_profile_idx = pos;
            } else {
                profiles.insert(0, custom);
                active_profile_idx = 0;
            }
        }
        let active_profile = profiles[active_profile_idx].clone();

        let queries_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(text("shell.pdf-redact.queries-placeholder"))
        });
        let reason_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(text("shell.pdf-redact.reason-placeholder"))
        });

        let selected_presets = PiiPreset::ALL.to_vec();
        let (mut candidates, scan_error) =
            match scan_foi_candidates(&pdf_bytes, &[], &selected_presets) {
                Ok(found) => (
                    found
                        .into_iter()
                        .map(|candidate| CandidateItem {
                            candidate,
                            selected: true,
                        })
                        .collect(),
                    None,
                ),
                Err(e) => (Vec::new(), Some(e)),
            };
        apply_profile_reasons(&mut candidates, &active_profile);

        let sidebar = self.sidebar_open;
        let state = Rc::new(RefCell::new(PdfRedactionDialogState {
            pdf_bytes,
            source_is_pdf,
            profiles,
            active_profile_idx,
            selected_presets,
            queries_input,
            reason_input,
            candidates,
            scan_error,
            stamp_reason_labels: true,
            redact_form_xobjects: true,
            redact_images: true,
            strip_classification_label: self.sensitivity_label.is_some(),
            write_audit_json: true,
            write_schedule: true,
            draw_mode: false,
            drag_preview: None,
            sidebar,
        }));
        self.document_memory.set(MEMORY_KEY, Some(state));
        self.sidebar_open = true;
        self.dialog = Default::default();
        cx.notify();
    }

    pub(crate) fn close_pdf_redaction_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(state) = self.pdf_redaction_dialog_state() {
            self.sidebar_open = state.borrow().sidebar;
        }
        self.pdf_redaction_dialog_discard();
        self.dialog = Default::default();
        self.focus_handle.focus(window, cx);
        cx.notify();
    }

    pub(crate) fn pdf_redaction_dialog_discard(&mut self) {
        self.document_memory.set(MEMORY_KEY, None::<Shared>);
    }

    fn rescan_pdf_redaction_candidates(&mut self, cx: &mut Context<Self>) {
        let Some(state_rc) = self.pdf_redaction_dialog_state() else {
            return;
        };
        let (pdf_bytes, presets, queries, profile) = {
            let st = state_rc.borrow();
            let raw_q = st.queries_input.read(cx).value().to_string();
            (
                st.pdf_bytes.clone(),
                st.selected_presets.clone(),
                parse_query_list(&raw_q),
                st.active_profile(),
            )
        };
        let (mut candidates, scan_error) =
            match scan_foi_candidates(&pdf_bytes, &queries, &presets) {
                Ok(found) => (
                    found
                        .into_iter()
                        .map(|candidate| CandidateItem {
                            candidate,
                            selected: true,
                        })
                        .collect(),
                    None,
                ),
                Err(e) => (Vec::new(), Some(e)),
            };
        apply_profile_reasons(&mut candidates, &profile);
        {
            let mut st = state_rc.borrow_mut();
            // Preserve user-drawn manual boxes across automatic PII/keyword rescans.
            let manual_items: Vec<CandidateItem> = st
                .candidates
                .iter()
                .filter(|c| c.candidate.category == "manual")
                .cloned()
                .collect();
            candidates.extend(manual_items);
            st.candidates = candidates;
            st.scan_error = scan_error;
        }
        cx.notify();
    }

    /// Run an independent third-party pre-disclosure FOI readiness check on the open PDF.
    fn run_foi_readiness_check(&mut self, cx: &mut Context<Self>) {
        let Some(state_rc) = self.pdf_redaction_dialog_state() else {
            return;
        };
        let (pdf_bytes, presets, queries) = {
            let st = state_rc.borrow();
            let raw_q = st.queries_input.read(cx).value().to_string();
            (
                st.pdf_bytes.clone(),
                st.selected_presets.clone(),
                parse_query_list(&raw_q),
            )
        };
        let qrefs: Vec<&str> = queries.iter().map(String::as_str).collect();
        match inspect_foi_readiness(&pdf_bytes, &presets, &qrefs) {
            Ok(rep) => {
                if rep.ready {
                    let pages = rep.page_count.to_string();
                    self.show_alert(
                        text("shell.pdf-redact.readiness-check"),
                        tformat("shell.pdf-redact.readiness-pass", &[("pages", &pages)]).into(),
                        cx,
                    );
                } else {
                    let failed = rep
                        .checks
                        .iter()
                        .filter(|c| !c.passed)
                        .map(|c| format!("{} ({})", c.id, c.detail))
                        .collect::<Vec<_>>()
                        .join(", ");
                    let pii = rep.residual_pii_candidates.len().to_string();
                    self.show_alert(
                        text("shell.pdf-redact.readiness-check"),
                        tformat(
                            "shell.pdf-redact.readiness-fail",
                            &[("failed", &failed), ("pii", &pii)],
                        )
                        .into(),
                        cx,
                    );
                }
            }
            Err(err) => {
                self.show_alert(
                    text("shell.pdf-redact.readiness-check"),
                    err.to_string().into(),
                    cx,
                );
            }
        }
    }

    fn save_redaction_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(state_rc) = self.pdf_redaction_dialog_state() else {
            return;
        };
        let source_name = self
            .current_file_name_str()
            .unwrap_or_else(|| "document.pdf".to_string());
        let project = {
            let st = state_rc.borrow();
            let profile = st.active_profile();
            let entries: Vec<FoiProjectEntry> = st
                .candidates
                .iter()
                .map(|c| FoiProjectEntry {
                    page_1based: c.candidate.page_1based,
                    rect: [
                        c.candidate.rect.x0,
                        c.candidate.rect.y0,
                        c.candidate.rect.x1,
                        c.candidate.rect.y1,
                    ],
                    category: c.candidate.category.clone(),
                    reason: c.candidate.suggested_reason.clone(),
                    note: String::new(),
                    selected: c.selected,
                })
                .collect();
            let mut proj = FoiRedactionProject::new(
                profile.id,
                &source_name,
                &st.pdf_bytes,
                (crate::clock::unix_millis() / 1000) as i64,
                entries,
            );
            proj.stamp_reason_labels = st.stamp_reason_labels;
            proj.strip_classification_label = st.strip_classification_label;
            proj
        };

        let suggested = suggest_companion_name(&source_name, ".sorane-redact.json");
        #[cfg(target_family = "wasm")]
        {
            let count = project.entries.len().to_string();
            match project.to_json_pretty() {
                Ok(json) => {
                    let status_msg = tformat(
                        "shell.pdf-redact.draft-saved",
                        &[("name", &suggested), ("count", &count)],
                    );
                    if !self.browser_export_noted(
                        suggested,
                        "application/json",
                        json.into_bytes(),
                        Some(status_msg.clone()),
                        window,
                        cx,
                    ) {
                        self.set_status(status_msg, cx);
                    }
                }
                Err(err) => {
                    self.show_alert(text("shell.pdf-redact.title"), err.into(), cx);
                }
            }
            return;
        }
        #[cfg(not(target_family = "wasm"))]
        {
            let dir = self
                .path
                .as_deref()
                .and_then(|p| p.parent())
                .map(|p| p.to_path_buf())
                .or_else(|| std::env::current_dir().ok())
                .unwrap_or_else(|| PathBuf::from("."));
            let prompt = cx.prompt_for_new_path(&dir, Some(&suggested));
            cx.spawn_in(window, async move |this, cx| {
                let Ok(Ok(Some(dest))) = prompt.await else {
                    return;
                };
                let dest_name = dest
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or(suggested);
                let count = project.entries.len().to_string();
                match project
                    .to_json_pretty()
                    .and_then(|s| std::fs::write(&dest, s).map_err(|e| e.to_string()))
                {
                    Ok(()) => {
                        let _ = this.update(cx, |this, cx| {
                            this.set_status(
                                tformat(
                                    "shell.pdf-redact.draft-saved",
                                    &[("name", &dest_name), ("count", &count)],
                                ),
                                cx,
                            );
                        });
                    }
                    Err(err) => {
                        let _ = this.update(cx, |this, cx| {
                            this.show_alert(text("shell.pdf-redact.title"), err.into(), cx);
                        });
                    }
                }
            })
            .detach();
        }
    }

    fn apply_loaded_redaction_draft(
        &mut self,
        name: &str,
        parsed: Result<FoiRedactionProject, String>,
        cx: &mut Context<Self>,
    ) {
        match parsed {
            Ok(project) => {
                let Some(st) = self.pdf_redaction_dialog_state() else {
                    return;
                };
                let hash_ok = {
                    let mut s = st.borrow_mut();
                    let ok = project.verify_source_sha256(&s.pdf_bytes);
                    if let Some(pos) =
                        s.profiles.iter().position(|p| p.id == project.law_profile)
                    {
                        s.active_profile_idx = pos;
                    }
                    s.stamp_reason_labels = project.stamp_reason_labels;
                    s.strip_classification_label = project.strip_classification_label;
                    s.candidates = project
                        .entries
                        .iter()
                        .map(|entry| {
                            let rbox = entry.to_redaction_box();
                            CandidateItem {
                                candidate: FoiCandidate {
                                    page_1based: rbox.page_1based,
                                    rect: rbox.rect,
                                    matched_text: if entry.note.is_empty() {
                                        format!(
                                            "{:.0}×{:.0} pt",
                                            rbox.rect.width(),
                                            rbox.rect.height()
                                        )
                                    } else {
                                        entry.note.clone()
                                    },
                                    category: entry.category.clone(),
                                    suggested_reason: entry.reason.clone(),
                                    context: format!(
                                        "P.{} ({:.0}, {:.0})–({:.0}, {:.0})",
                                        rbox.page_1based,
                                        rbox.rect.x0,
                                        rbox.rect.y0,
                                        rbox.rect.x1,
                                        rbox.rect.y1
                                    ),
                                },
                                selected: entry.selected,
                            }
                        })
                        .collect();
                    ok
                };
                let count = project.entries.len().to_string();
                self.set_status(
                    tformat(
                        "shell.pdf-redact.draft-loaded",
                        &[("name", &name), ("count", &count)],
                    ),
                    cx,
                );
                if !hash_ok {
                    self.show_alert(
                        text("shell.pdf-redact.title"),
                        text("shell.pdf-redact.draft-hash-mismatch"),
                        cx,
                    );
                }
                cx.notify();
            }
            Err(err) => {
                self.show_alert(text("shell.pdf-redact.title"), err.into(), cx);
            }
        }
    }

    fn load_redaction_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pdf_redaction_dialog_state().is_none() {
            return;
        }
        #[cfg(not(target_family = "wasm"))]
        {
            let picked = cx.prompt_for_paths(PathPromptOptions {
                files: true,
                directories: false,
                filters: crate::open_filters::extensions_filters("file.open-filter.subset.json", &[ibis_formats::document_types::EXT_JSON]),
                multiple: false,
                prompt: Some(text("shell.pdf-redact.load-draft")),
            });
            cx.spawn_in(window, async move |this, cx| {
                let Ok(Ok(Some(paths))) = picked.await else {
                    return;
                };
                let Some(path) = paths.into_iter().next() else {
                    return;
                };
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "draft.sorane-redact.json".to_string());
                let parsed = std::fs::read_to_string(&path)
                    .map_err(|e| e.to_string())
                    .and_then(|s| FoiRedactionProject::from_json_str(&s));
                let _ = this.update(cx, |this, cx| {
                    this.apply_loaded_redaction_draft(&name, parsed, cx);
                });
            })
            .detach();
        }
        #[cfg(target_family = "wasm")]
        {
            cx.spawn_in(window, async move |this, cx| {
                let picked = crate::web::pick_files(".json,.sorane-redact.json").await;
                let (name, parsed) = match picked {
                    Ok(mut files) => {
                        let Some((name, bytes)) = files.drain(..).next() else {
                            return;
                        };
                        let parsed = String::from_utf8(bytes)
                            .map_err(|e| e.to_string())
                            .and_then(|s| FoiRedactionProject::from_json_str(&s));
                        (name, parsed)
                    }
                    Err(err) => ("draft.sorane-redact.json".to_string(), Err(err)),
                };
                let _ = this.update(cx, |this, cx| {
                    this.apply_loaded_redaction_draft(&name, parsed, cx);
                });
            })
            .detach();
        }
    }

    fn export_foi_review_preview_pdf(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(state_rc) = self.pdf_redaction_dialog_state() else {
            return;
        };
        let (pdf_bytes, labeled_boxes) = {
            let st = state_rc.borrow();
            let override_raw = st.reason_input.read(cx).value().to_string();
            let override_opt = (!override_raw.trim().is_empty()).then(|| override_raw.trim().to_string());
            let items: Vec<(RedactionBox, String)> = st
                .candidates
                .iter()
                .filter(|c| c.selected)
                .map(|c| {
                    let rbox = RedactionBox {
                        page_1based: c.candidate.page_1based,
                        rect: c.candidate.rect,
                    };
                    let lbl = override_opt
                        .clone()
                        .unwrap_or_else(|| c.candidate.suggested_reason.clone());
                    (rbox, lbl)
                })
                .collect();
            if items.is_empty() {
                drop(st);
                self.show_alert(
                    text("shell.pdf-redact.title"),
                    text("shell.pdf-redact.error-empty"),
                    cx,
                );
                return;
            }
            (st.pdf_bytes.clone(), items)
        };

        let source_name = self
            .current_file_name_str()
            .unwrap_or_else(|| "document.pdf".to_string());
        let suggested = suggest_companion_name(&source_name, "-review-preview.pdf");

        #[cfg(target_family = "wasm")]
        {
            crate::web::local_fonts_start();
            cx.spawn_in(window, async move |this, cx| {
                crate::web::ensure_pdf_banner_cjk_font().await;
                let generated = generate_foi_review_preview_pdf(&pdf_bytes, &labeled_boxes, None);
                let _ = this.update_in(cx, |this, window, cx| match generated {
                    Ok(bytes) => {
                        let status_msg =
                            tformat("shell.pdf-redact.review-saved", &[("name", &suggested)]);
                        let status_after = status_msg.clone();
                        let waiting = this.download_gated(
                            suggested,
                            "application/pdf".to_string(),
                            bytes,
                            crate::host::LocalSaveKind::Export,
                            Some(Box::new(move |this, _window, cx| {
                                this.set_status(status_after, cx);
                            })),
                            window,
                            cx,
                        );
                        if !waiting {
                            this.set_status(status_msg, cx);
                        }
                    }
                    Err(err) => {
                        this.show_alert(text("shell.pdf-redact.title"), err.into(), cx);
                    }
                });
            })
            .detach();
            return;
        }

        #[cfg(not(target_family = "wasm"))]
        {
            let dir = self
                .path
                .as_deref()
                .and_then(|p| p.parent())
                .map(|p| p.to_path_buf())
                .or_else(|| std::env::current_dir().ok())
                .unwrap_or_else(|| PathBuf::from("."));
            let prompt = cx.prompt_for_new_path(&dir, Some(&suggested));
            cx.spawn_in(window, async move |this, cx| {
                let Ok(Ok(Some(dest))) = prompt.await else {
                    return;
                };
                let dest_name = dest
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or(suggested);
                match generate_foi_review_preview_pdf(&pdf_bytes, &labeled_boxes, None)
                    .and_then(|bytes| std::fs::write(&dest, bytes).map_err(|e| e.to_string()))
                {
                    Ok(()) => {
                        let _ = this.update(cx, |this, cx| {
                            this.set_status(
                                tformat("shell.pdf-redact.review-saved", &[("name", &dest_name)]),
                                cx,
                            );
                        });
                    }
                    Err(err) => {
                        let _ = this.update(cx, |this, cx| {
                            this.show_alert(text("shell.pdf-redact.title"), err.into(), cx);
                        });
                    }
                }
            })
            .detach();
        }
    }

    /// File > Batch FOI PDF Redaction (Folder / Files)….
    pub fn open_pdf_batch_redaction(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        #[cfg(target_family = "wasm")]
        {
            if !crate::host::export_allowed("zip") {
                self.set_status(
                    crate::i18n::text("shell.host.export-not-allowed").to_string(),
                    cx,
                );
                return;
            }
            crate::web::local_fonts_start();
            cx.spawn_in(window, async move |this, cx| {
                let picked = match crate::web::pick_files(".pdf").await {
                    Ok(files) => files,
                    Err(err) => {
                        let _ = this.update(cx, |this, cx| {
                            this.show_alert(
                                text("shell.pdf-redact.batch-title"),
                                err.into(),
                                cx,
                            );
                        });
                        return;
                    }
                };
                if picked.is_empty() {
                    return;
                }
                let mut inputs: Vec<(String, Vec<u8>)> = picked
                    .into_iter()
                    .filter(|(name, _)| {
                        let lower = name.to_ascii_lowercase();
                        lower.ends_with(".pdf") && !lower.ends_with("-redacted.pdf")
                    })
                    .collect();
                inputs.sort_by(|a, b| a.0.cmp(&b.0));
                if inputs.is_empty() {
                    let _ = this.update(cx, |this, cx| {
                        this.show_alert(
                            text("shell.pdf-redact.batch-title"),
                            text("shell.pdf-redact.batch-empty"),
                            cx,
                        );
                    });
                    return;
                }

                crate::web::ensure_pdf_banner_cjk_font().await;
                let profile = FoiLawProfile::jp_national_foi();
                let config = BatchRedactionConfig {
                    presets: PiiPreset::ALL.to_vec(),
                    queries: Vec::new(),
                    profile: profile.clone(),
                    stamp_reason_labels: true,
                    strip_classification_label: false,
                    created_unix: (crate::clock::unix_millis() / 1000) as i64,
                };
                let out = execute_batch_pdf_redaction(&inputs, &config);
                let zip_bytes = match pack_batch_redaction_zip(&out, &profile) {
                    Ok(bytes) => bytes,
                    Err(err) => {
                        let _ = this.update(cx, |this, cx| {
                            this.show_alert(
                                text("shell.pdf-redact.batch-title"),
                                err.into(),
                                cx,
                            );
                        });
                        return;
                    }
                };

                let ok_str = out.summary.succeeded_files.to_string();
                let total_str = out.summary.total_files.to_string();
                let verified_str = out.summary.verified_zero_leak_files.to_string();
                let ready_str = out.summary.foi_ready_files.to_string();
                let boxes_str = out.summary.total_redactions.to_string();
                let msg = tformat(
                    "shell.pdf-redact.batch-done",
                    &[
                        ("dir", &"redacted-batch.zip"),
                        ("ok", &ok_str),
                        ("total", &total_str),
                        ("verified", &verified_str),
                        ("ready", &ready_str),
                        ("boxes", &boxes_str),
                    ],
                );
                let _ = this.update_in(cx, |this, window, cx| {
                    let waiting = this.browser_export_noted(
                        "redacted-batch.zip".to_string(),
                        "application/zip",
                        zip_bytes,
                        Some(msg.clone()),
                        window,
                        cx,
                    );
                    if !waiting {
                        this.set_status(msg.clone(), cx);
                        this.show_alert(text("shell.pdf-redact.batch-title"), msg.into(), cx);
                    }
                });
            })
            .detach();
            return;
        }
        #[cfg(not(target_family = "wasm"))]
        {
            let picked = cx.prompt_for_paths(PathPromptOptions {
                files: false,
                directories: true,
                filters: Vec::new(),
                multiple: false,
                prompt: Some(text("shell.pdf-redact.batch-choose-dir")),
            });
            cx.spawn_in(window, async move |this, cx| {
                let Ok(Ok(Some(paths))) = picked.await else {
                    return;
                };
                let Some(in_dir) = paths.into_iter().next() else {
                    return;
                };
                let mut pdf_paths: Vec<PathBuf> = std::fs::read_dir(&in_dir)
                    .ok()
                    .into_iter()
                    .flatten()
                    .flatten()
                    .map(|e| e.path())
                    .filter(|p| {
                        p.is_file()
                            && p.extension()
                                .and_then(|e| e.to_str())
                                .is_some_and(|e| e.eq_ignore_ascii_case("pdf"))
                            && !p
                                .file_name()
                                .and_then(|n| n.to_str())
                                .unwrap_or("")
                                .ends_with("-redacted.pdf")
                    })
                    .collect();
                pdf_paths.sort();
                if pdf_paths.is_empty() {
                    let _ = this.update(cx, |this, cx| {
                        this.show_alert(
                            text("shell.pdf-redact.batch-title"),
                            text("shell.pdf-redact.batch-empty"),
                            cx,
                        );
                    });
                    return;
                }

                let profile = FoiLawProfile::discover_for_dir(&in_dir)
                    .map(|(_, p)| p)
                    .unwrap_or_else(FoiLawProfile::jp_national_foi);
                let mut inputs = Vec::with_capacity(pdf_paths.len());
                for p in &pdf_paths {
                    let name = p
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("document.pdf")
                        .to_string();
                    if let Ok(bytes) = std::fs::read(p) {
                        inputs.push((name, bytes));
                    }
                }
                let config = BatchRedactionConfig {
                    presets: PiiPreset::ALL.to_vec(),
                    queries: Vec::new(),
                    profile: profile.clone(),
                    stamp_reason_labels: true,
                    strip_classification_label: false,
                    created_unix: (crate::clock::unix_millis() / 1000) as i64,
                };
                let out = execute_batch_pdf_redaction(&inputs, &config);
                let out_dir = in_dir.join("redacted-batch");
                if let Err(err) = std::fs::create_dir_all(&out_dir) {
                    let _ = this.update(cx, |this, cx| {
                        this.show_alert(
                            text("shell.pdf-redact.batch-title"),
                            err.to_string().into(),
                            cx,
                        );
                    });
                    return;
                }

                for file in &out.files {
                    if let Some(ref pdf) = file.redacted_pdf {
                        let _ = std::fs::write(out_dir.join(&file.summary.redacted_filename), pdf);
                    }
                    if let Some(ref audit) = file.audit_json {
                        let _ = std::fs::write(out_dir.join(&file.summary.audit_filename), audit);
                    }
                }
                if let Ok(sum_bytes) = serde_json::to_vec_pretty(&out.summary) {
                    let _ = std::fs::write(out_dir.join("batch-summary.json"), sum_bytes);
                }
                let _ = std::fs::write(
                    out_dir.join("non-disclosure-schedule.csv"),
                    render_foi_schedule_csv(&out.schedule_rows, &profile),
                );
                let _ = std::fs::write(
                    out_dir.join("non-disclosure-schedule.md"),
                    render_foi_schedule_markdown("一括不開示箇所一覧表", &out.schedule_rows, &profile),
                );
                if let Ok(xlsx) = build_foi_schedule_xlsx(&out.schedule_rows, &profile) {
                    let _ = std::fs::write(out_dir.join("non-disclosure-schedule.xlsx"), xlsx);
                }

                let dir_str = out_dir.display().to_string();
                let ok_str = out.summary.succeeded_files.to_string();
                let total_str = out.summary.total_files.to_string();
                let verified_str = out.summary.verified_zero_leak_files.to_string();
                let ready_str = out.summary.foi_ready_files.to_string();
                let boxes_str = out.summary.total_redactions.to_string();
                let msg = tformat(
                    "shell.pdf-redact.batch-done",
                    &[
                        ("dir", &dir_str),
                        ("ok", &ok_str),
                        ("total", &total_str),
                        ("verified", &verified_str),
                        ("ready", &ready_str),
                        ("boxes", &boxes_str),
                    ],
                );
                let _ = this.update(cx, |this, cx| {
                    this.set_status(msg.clone(), cx);
                    this.show_alert(text("shell.pdf-redact.batch-title"), msg.into(), cx);
                });
            })
            .detach();
        }
    }

    fn export_redacted_pdf(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(state_rc) = self.pdf_redaction_dialog_state() else {
            return;
        };
        let (
            pdf_bytes,
            profile,
            selected_candidates,
            reason_override,
            stamp_reason_labels,
            redact_form_xobjects,
            redact_images,
            strip_classification_label,
            write_audit_json,
            write_schedule,
        ) = {
            let st = state_rc.borrow();
            let selected: Vec<FoiCandidate> = st
                .candidates
                .iter()
                .filter(|c| c.selected)
                .map(|c| c.candidate.clone())
                .collect();
            if selected.is_empty() {
                drop(st);
                self.show_alert(
                    text("shell.pdf-redact.title"),
                    text("shell.pdf-redact.error-empty"),
                    cx,
                );
                return;
            }
            let r_raw = st.reason_input.read(cx).value().to_string();
            let r_opt = (!r_raw.trim().is_empty()).then(|| r_raw.trim().to_string());
            (
                st.pdf_bytes.clone(),
                st.active_profile(),
                selected,
                r_opt,
                st.stamp_reason_labels,
                st.redact_form_xobjects,
                st.redact_images,
                st.strip_classification_label,
                st.write_audit_json,
                st.write_schedule,
            )
        };

        let source_name = self
            .current_file_name_str()
            .unwrap_or_else(|| "document.pdf".to_string());
        let suggested = suggest_redacted_pdf_name(&source_name, strip_classification_label);
        let schedule_items: Vec<(usize, String, String, String)> = selected_candidates
            .iter()
            .map(|c| {
                let code = reason_override
                    .clone()
                    .unwrap_or_else(|| c.suggested_reason.clone());
                (c.page_1based, c.category.clone(), code, String::new())
            })
            .collect();

        #[cfg(target_family = "wasm")]
        {
            if stamp_reason_labels {
                crate::web::local_fonts_start();
            }
            cx.spawn_in(window, async move |this, cx| {
                if stamp_reason_labels {
                    crate::web::ensure_pdf_banner_cjk_font().await;
                }
                let now_unix = (crate::clock::unix_millis() / 1000) as i64;
                let req = FoiRedactionRequest {
                    pdf_bytes: &pdf_bytes,
                    source_filename: &source_name,
                    output_filename: &suggested,
                    law_profile_id: &profile.id,
                    selected_candidates: &selected_candidates,
                    default_reason_override: reason_override.as_deref(),
                    stamp_reason_labels,
                    redact_form_xobjects,
                    redact_images,
                    strip_classification_label,
                    created_unix: now_unix,
                };
                let outcome = execute_foi_redaction_pipeline(&req);
                let _ = this.update_in(cx, |this, window, cx| match outcome {
                    Ok(out) => {
                        let count_str = out.boxes_applied.to_string();
                        let status_msg = tformat(
                            "shell.pdf-redact.saved",
                            &[("name", &suggested), ("count", &count_str)],
                        );
                        let audit_download = write_audit_json
                            .then(|| {
                                serde_json::to_vec_pretty(&out.audit_json).ok().map(|b| {
                                    (
                                        suggested.replace(".pdf", ".audit.json"),
                                        "application/json".to_string(),
                                        b,
                                    )
                                })
                            })
                            .flatten();
                        let sched_download = write_schedule.then(|| {
                            let rows = build_schedule_rows(&source_name, &schedule_items, &profile);
                            (
                                suggested.replace(".pdf", "-schedule.csv"),
                                "text/csv;charset=utf-8".to_string(),
                                render_foi_schedule_csv(&rows, &profile),
                            )
                        });
                        this.close_pdf_redaction_dialog(window, cx);
                        let status_after = status_msg.clone();
                        let waiting = this.download_gated(
                            suggested,
                            "application/pdf".to_string(),
                            out.pdf_bytes,
                            crate::host::LocalSaveKind::Export,
                            Some(Box::new(move |this, _window, cx| {
                                this.set_status(status_after, cx);
                            })),
                            window,
                            cx,
                        );
                        if !waiting {
                            if let Some((aname, amime, abytes)) = audit_download {
                                let _ = this.download_gated(
                                    aname,
                                    amime,
                                    abytes,
                                    crate::host::LocalSaveKind::Export,
                                    None,
                                    window,
                                    cx,
                                );
                            }
                            if let Some((sname, smime, sbytes)) = sched_download {
                                let _ = this.download_gated(
                                    sname,
                                    smime,
                                    sbytes,
                                    crate::host::LocalSaveKind::Export,
                                    None,
                                    window,
                                    cx,
                                );
                            }
                            this.set_status(status_msg, cx);
                        }
                    }
                    Err(err) => {
                        this.show_alert(text("shell.pdf-redact.title"), err.into(), cx);
                    }
                });
            })
            .detach();
            return;
        }

        #[cfg(not(target_family = "wasm"))]
        {
            let dir = self
                .path
                .as_deref()
                .and_then(|p| p.parent())
                .map(|p| p.to_path_buf())
                .or_else(|| std::env::current_dir().ok())
                .unwrap_or_else(|| PathBuf::from("."));

            self.close_pdf_redaction_dialog(window, cx);
            let prompt = cx.prompt_for_new_path(&dir, Some(&suggested));
            cx.spawn_in(window, async move |this, cx| {
                let Ok(Ok(Some(dest))) = prompt.await else {
                    return;
                };
                let dest_name = dest
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| suggested.clone());
                let now_unix = (crate::clock::unix_millis() / 1000) as i64;
                let req = FoiRedactionRequest {
                    pdf_bytes: &pdf_bytes,
                    source_filename: &source_name,
                    output_filename: &dest_name,
                    law_profile_id: &profile.id,
                    selected_candidates: &selected_candidates,
                    default_reason_override: reason_override.as_deref(),
                    stamp_reason_labels,
                    redact_form_xobjects,
                    redact_images,
                    strip_classification_label,
                    created_unix: now_unix,
                };
                match execute_foi_redaction_pipeline(&req) {
                    Ok(out) => {
                        if let Err(err) = std::fs::write(&dest, &out.pdf_bytes) {
                            let _ = this.update(cx, |this, cx| {
                                this.show_alert(
                                    text("shell.pdf-redact.title"),
                                    err.to_string().into(),
                                    cx,
                                );
                            });
                            return;
                        }
                        if write_audit_json {
                            let audit_path = dest.with_extension("audit.json");
                            if let Ok(audit_bytes) = serde_json::to_vec_pretty(&out.audit_json) {
                                let _ = std::fs::write(&audit_path, &audit_bytes);
                            }
                        }
                        if write_schedule {
                            let rows = build_schedule_rows(&source_name, &schedule_items, &profile);
                            let csv_path = dest.with_extension("schedule.csv");
                            let _ =
                                std::fs::write(&csv_path, render_foi_schedule_csv(&rows, &profile));
                            if let Ok(xlsx) = build_foi_schedule_xlsx(&rows, &profile) {
                                let xlsx_path = dest.with_extension("schedule.xlsx");
                                let _ = std::fs::write(&xlsx_path, xlsx);
                            }
                        }
                        let count_str = out.boxes_applied.to_string();
                        let _ = this.update(cx, |this, cx| {
                            this.set_status(
                                tformat(
                                    "shell.pdf-redact.saved",
                                    &[("name", &dest_name), ("count", &count_str)],
                                ),
                                cx,
                            );
                        });
                    }
                    Err(err) => {
                        let _ = this.update(cx, |this, cx| {
                            this.show_alert(text("shell.pdf-redact.title"), err.into(), cx);
                        });
                    }
                }
            })
            .detach();
        }
    }

    pub(crate) fn pdf_redaction_dialog(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<chrome::SidebarPanel> {
        let state_rc = self.pdf_redaction_dialog_state()?;
        let state = state_rc.borrow();
        if state.draw_mode {
            return None;
        }

        let source_is_pdf = state.source_is_pdf;
        let profiles: Vec<(String, String)> = state
            .profiles
            .iter()
            .map(|p| (p.id.clone(), p.title.clone()))
            .collect();
        let active_profile_idx = state.active_profile_idx;
        let selected_presets = state.selected_presets.clone();
        let queries_input = state.queries_input.clone();
        let reason_input = state.reason_input.clone();
        let candidates = state.candidates.clone();
        let scan_error = state.scan_error.clone();
        let stamp_reason_labels = state.stamp_reason_labels;
        let redact_form_xobjects = state.redact_form_xobjects;
        let redact_images = state.redact_images;
        let strip_classification_label = state.strip_classification_label;
        let write_audit_json = state.write_audit_json;
        let write_schedule = state.write_schedule;
        drop(state);

        // 0. Law / Municipal Ordinance profile chips
        let mut profile_row = h_flex().gap_1().flex_wrap();
        for (p_idx, (_pid, ptitle)) in profiles.iter().enumerate() {
            let active = p_idx == active_profile_idx;
            profile_row = profile_row.child(
                div()
                    .id(("pdf-redact-law-profile", p_idx))
                    .px_2()
                    .py(px(3.))
                    .rounded(px(4.))
                    .border_1()
                    .text_xs()
                    .cursor_pointer()
                    .bg(if active { rgb(0x1d4ed8) } else { rgb(0xf8f9fa) })
                    .border_color(if active { rgb(0x1d4ed8) } else { rgb(0xdadce0) })
                    .text_color(if active { rgb(0xffffff) } else { rgb(0x3c4043) })
                    .font_weight(if active {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::NORMAL
                    })
                    .child(SharedString::from(ptitle.clone()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(st) = this.pdf_redaction_dialog_state() {
                            {
                                let mut s = st.borrow_mut();
                                if p_idx < s.profiles.len() {
                                    s.active_profile_idx = p_idx;
                                    let prof = s.active_profile();
                                    apply_profile_reasons(&mut s.candidates, &prof);
                                }
                            }
                            cx.notify();
                        }
                    })),
            );
        }

        // 1. PII preset toggle chips
        let mut preset_row = h_flex().gap_1().flex_wrap();
        for (idx, &(preset, label_key)) in ALL_PRESET_ITEMS.iter().enumerate() {
            let active = selected_presets.contains(&preset);
            preset_row = preset_row.child(
                div()
                    .id(("pdf-redact-preset", idx))
                    .px_2()
                    .py(px(3.))
                    .rounded(px(4.))
                    .border_1()
                    .text_xs()
                    .cursor_pointer()
                    .bg(if active { rgb(0x111827) } else { rgb(0xf8f9fa) })
                    .border_color(if active { rgb(0x111827) } else { rgb(0xdadce0) })
                    .text_color(if active { rgb(0xffffff) } else { rgb(0x3c4043) })
                    .font_weight(if active {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::NORMAL
                    })
                    .child(text(label_key))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(st) = this.pdf_redaction_dialog_state() {
                            {
                                let mut s = st.borrow_mut();
                                if let Some(pos) =
                                    s.selected_presets.iter().position(|p| *p == preset)
                                {
                                    s.selected_presets.remove(pos);
                                } else {
                                    s.selected_presets.push(preset);
                                }
                            }
                            this.rescan_pdf_redaction_candidates(cx);
                        }
                    })),
            );
        }

        // 2. Custom keywords row + Rescan button
        let query_row = h_flex()
            .gap_2()
            .items_center()
            .child(
                div()
                    .flex_1()
                    .child(gpui_kit::component::input::Input::new(&queries_input).small()),
            )
            .child(
                chrome::action_button("pdf-redact-rescan")
                    .small()
                    .label(text("shell.pdf-redact.rescan"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.rescan_pdf_redaction_candidates(cx);
                    })),
            );

        // 3. Candidate preview list with per-item clickable statutory reason pill
        let selected_count = candidates.iter().filter(|c| c.selected).count();
        let total_count = candidates.len();
        let summary_text = SharedString::from(tformat(
            "shell.pdf-redact.candidates-summary",
            &[
                ("selected", &selected_count.to_string()),
                ("total", &total_count.to_string()),
            ],
        ));

        let mut cand_list = v_flex()
            .id("pdf-redact-candidates-list")
            .max_h(px(175.))
            .overflow_y_scroll()
            .gap_1()
            .p_2()
            .rounded(px(6.))
            .border_1()
            .border_color(rgb(0xdadce0))
            .bg(rgb(0xfafafa));

        if let Some(ref err) = scan_error {
            cand_list = cand_list.child(
                div()
                    .text_xs()
                    .text_color(rgb(0xb91c1c))
                    .child(SharedString::from(err.clone())),
            );
        } else if candidates.is_empty() {
            cand_list = cand_list.child(
                div()
                    .text_xs()
                    .text_color(rgb(0x5f6368))
                    .child(text("shell.pdf-redact.candidates-empty")),
            );
        } else {
            for (idx, item) in candidates.iter().enumerate() {
                let checked = item.selected;
                let page_label = SharedString::from(format!("P.{}", item.candidate.page_1based));
                let cat_label = category_display_label(&item.candidate.category);
                let matched = SharedString::from(item.candidate.matched_text.clone());
                let reason = SharedString::from(item.candidate.suggested_reason.clone());
                let ctx_snippet = SharedString::from(item.candidate.context.clone());

                cand_list = cand_list.child(
                    div()
                        .id(("pdf-redact-cand", idx))
                        .px_2()
                        .py(px(4.))
                        .rounded(px(4.))
                        .border_1()
                        .cursor_pointer()
                        .bg(if checked { rgb(0xffffff) } else { rgb(0xf3f4f6) })
                        .border_color(if checked { rgb(0x9ca3af) } else { rgb(0xe5e7eb) })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(st) = this.pdf_redaction_dialog_state() {
                                if let Some(slot) = st.borrow_mut().candidates.get_mut(idx) {
                                    slot.selected = !slot.selected;
                                }
                                cx.notify();
                            }
                        }))
                        .child(
                            v_flex()
                                .gap(px(2.))
                                .child(
                                    h_flex()
                                        .gap_2()
                                        .items_center()
                                        .child(
                                            div()
                                                .text_xs()
                                                .font_weight(FontWeight::BOLD)
                                                .text_color(if checked {
                                                    rgb(0x111827)
                                                } else {
                                                    rgb(0x9ca3af)
                                                })
                                                .child(if checked { "[✓]" } else { "[ ]" }),
                                        )
                                        .child(
                                            div()
                                                .px(px(4.))
                                                .py(px(1.))
                                                .rounded(px(3.))
                                                .bg(rgb(0x111827))
                                                .text_color(rgb(0xffffff))
                                                .text_xs()
                                                .child(page_label),
                                        )
                                        .child(
                                            div()
                                                .px(px(4.))
                                                .py(px(1.))
                                                .rounded(px(3.))
                                                .bg(rgb(0xe5e7eb))
                                                .text_color(rgb(0x374151))
                                                .text_xs()
                                                .child(cat_label),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .text_xs()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(rgb(0x111827))
                                                .child(matched),
                                        )
                                        .child(
                                            div()
                                                .id(("pdf-redact-cycle-reason", idx))
                                                .px(px(5.))
                                                .py(px(1.))
                                                .rounded(px(3.))
                                                .border_1()
                                                .border_color(rgb(0x93c5fd))
                                                .bg(rgb(0xeff6ff))
                                                .text_xs()
                                                .text_color(rgb(0x1d4ed8))
                                                .cursor_pointer()
                                                .child(reason)
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    cx.stop_propagation();
                                                    if let Some(st) =
                                                        this.pdf_redaction_dialog_state()
                                                    {
                                                        let mut s = st.borrow_mut();
                                                        let prof = s.active_profile();
                                                        if let Some(slot) =
                                                            s.candidates.get_mut(idx)
                                                        {
                                                            slot.candidate.suggested_reason = prof
                                                                .next_reason_code(
                                                                    &slot.candidate.suggested_reason,
                                                                );
                                                        }
                                                    }
                                                    cx.notify();
                                                })),
                                        )
                                        .children((item.candidate.category == "manual").then(|| {
                                            div()
                                                .id(("pdf-redact-del-manual", idx))
                                                .px(px(4.))
                                                .rounded(px(3.))
                                                .text_xs()
                                                .text_color(rgb(0xb91c1c))
                                                .cursor_pointer()
                                                .child("×")
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    cx.stop_propagation();
                                                    if let Some(st) =
                                                        this.pdf_redaction_dialog_state()
                                                    {
                                                        let mut s = st.borrow_mut();
                                                        if idx < s.candidates.len() {
                                                            s.candidates.remove(idx);
                                                        }
                                                    }
                                                    cx.notify();
                                                }))
                                        })),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(rgb(0x6b7280))
                                        .child(ctx_snippet),
                                ),
                        ),
                );
            }
        }

        let select_bar = h_flex()
            .justify_between()
            .items_center()
            .gap_2()
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(summary_text),
            )
            .child(
                h_flex()
                    .gap_1()
                    .children(source_is_pdf.then(|| {
                        chrome::action_button("pdf-redact-draw-page")
                            .small()
                            .label(text("shell.pdf-redact.draw-on-page"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.pdf_redaction_set_draw_mode(true, window, cx);
                            }))
                    }))
                    .child(
                        chrome::action_button("pdf-redact-sel-all")
                            .small()
                            .label(text("shell.pdf-redact.select-all"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(st) = this.pdf_redaction_dialog_state() {
                                    for c in &mut st.borrow_mut().candidates {
                                        c.selected = true;
                                    }
                                    cx.notify();
                                }
                            })),
                    )
                    .child(
                        chrome::action_button("pdf-redact-sel-none")
                            .small()
                            .label(text("shell.pdf-redact.select-none"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(st) = this.pdf_redaction_dialog_state() {
                                    for c in &mut st.borrow_mut().candidates {
                                        c.selected = false;
                                    }
                                    cx.notify();
                                }
                            })),
                    ),
            );

        // 4. Workflow toolbar (FOI Readiness Check, Approval Review Preview PDF, Draft Save/Load)
        let workflow_bar = h_flex()
            .gap_1()
            .flex_wrap()
            .child(
                chrome::action_button("pdf-redact-readiness")
                    .small()
                    .label(text("shell.pdf-redact.readiness-check"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.run_foi_readiness_check(cx);
                    })),
            )
            .child(
                chrome::action_button("pdf-redact-review-pdf")
                    .small()
                    .label(text("shell.pdf-redact.review-preview"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.export_foi_review_preview_pdf(window, cx);
                    })),
            )
            .child(
                chrome::action_button("pdf-redact-save-draft")
                    .small()
                    .label(text("shell.pdf-redact.save-draft"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.save_redaction_draft(window, cx);
                    })),
            )
            .child(
                chrome::action_button("pdf-redact-load-draft")
                    .small()
                    .label(text("shell.pdf-redact.load-draft"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.load_redaction_draft(window, cx);
                    })),
            );

        // 5. Assemble modal body
        let mut body = v_flex()
            .gap_2()
            .w(px(560.))
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(0x4b5563))
                    .child(text("shell.pdf-redact.intro")),
            );
        if !source_is_pdf {
            body = body.child(
                div()
                    .px_2()
                    .py(px(4.))
                    .rounded(px(4.))
                    .bg(rgb(0xeff6ff))
                    .border_1()
                    .border_color(rgb(0x93c5fd))
                    .text_xs()
                    .text_color(rgb(0x1e40af))
                    .child(text("shell.pdf-redact.office-converted-note")),
            );
        }
        #[cfg(target_family = "wasm")]
        {
            body = body.child(
                div()
                    .px_2()
                    .py(px(4.))
                    .rounded(px(4.))
                    .bg(rgb(0xecfdf5))
                    .border_1()
                    .border_color(rgb(0x6ee7b7))
                    .text_xs()
                    .text_color(rgb(0x065f46))
                    .child(text("shell.pdf-redact.wasm-local-note")),
            );
        }
        body = body
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(text("shell.pdf-redact.law-profile")),
                    )
                    .child(profile_row),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(text("shell.pdf-redact.presets")),
                    )
                    .child(preset_row),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(text("shell.pdf-redact.queries")),
                    )
                    .child(query_row),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(select_bar)
                    .child(cand_list)
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(0x6b7280))
                            .child(text("shell.pdf-redact.reason-cycle-hint")),
                    ),
            )
            .child(workflow_bar)
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(text("shell.pdf-redact.reason-label")),
                    )
                    .child(gpui_kit::component::input::Input::new(&reason_input).small()),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(chrome::checkbox_row(
                        "",
                        [chrome::Checkbox::new("pdf-redact-opt-reasons")
                            .label(text("shell.pdf-redact.opt-stamp-reasons"))
                            .checked(stamp_reason_labels)
                            .on_click(cx.listener(|e, on: &bool, _, cx| {
                                if let Some(st) = e.pdf_redaction_dialog_state() {
                                    st.borrow_mut().stamp_reason_labels = *on;
                                    cx.notify();
                                }
                            }))],
                    ))
                    .child(chrome::checkbox_row(
                        "",
                        [chrome::Checkbox::new("pdf-redact-opt-forms")
                            .label(text("shell.pdf-redact.opt-forms"))
                            .checked(redact_form_xobjects)
                            .on_click(cx.listener(|e, on: &bool, _, cx| {
                                if let Some(st) = e.pdf_redaction_dialog_state() {
                                    st.borrow_mut().redact_form_xobjects = *on;
                                    cx.notify();
                                }
                            }))],
                    ))
                    .child(chrome::checkbox_row(
                        "",
                        [chrome::Checkbox::new("pdf-redact-opt-images")
                            .label(text("shell.pdf-redact.opt-images"))
                            .checked(redact_images)
                            .on_click(cx.listener(|e, on: &bool, _, cx| {
                                if let Some(st) = e.pdf_redaction_dialog_state() {
                                    st.borrow_mut().redact_images = *on;
                                    cx.notify();
                                }
                            }))],
                    ))
                    .child(chrome::checkbox_row(
                        "",
                        [chrome::Checkbox::new("pdf-redact-opt-strip-label")
                            .label(text("shell.pdf-redact.opt-strip-label"))
                            .checked(strip_classification_label)
                            .on_click(cx.listener(|e, on: &bool, _, cx| {
                                if let Some(st) = e.pdf_redaction_dialog_state() {
                                    st.borrow_mut().strip_classification_label = *on;
                                    cx.notify();
                                }
                            }))],
                    ))
                    .child(chrome::checkbox_row(
                        "",
                        [chrome::Checkbox::new("pdf-redact-opt-audit")
                            .label(text("shell.pdf-redact.opt-audit"))
                            .checked(write_audit_json)
                            .on_click(cx.listener(|e, on: &bool, _, cx| {
                                if let Some(st) = e.pdf_redaction_dialog_state() {
                                    st.borrow_mut().write_audit_json = *on;
                                    cx.notify();
                                }
                            }))],
                    ))
                    .child(chrome::checkbox_row(
                        "",
                        [chrome::Checkbox::new("pdf-redact-opt-schedule")
                            .label(text("shell.pdf-redact.opt-schedule"))
                            .checked(write_schedule)
                            .on_click(cx.listener(|e, on: &bool, _, cx| {
                                if let Some(st) = e.pdf_redaction_dialog_state() {
                                    st.borrow_mut().write_schedule = *on;
                                    cx.notify();
                                }
                            }))],
                    )),
            );

        let actions = chrome::action_bar()
            .action(
                chrome::ActionDefinition::new(
                    "pdf-redact-export",
                    text("shell.pdf-redact.export"),
                    chrome::ActionButtonKind::Primary,
                )
                .on_click(cx.listener(|e, _, w, cx| e.export_redacted_pdf(w, cx))),
            )
            .action(chrome::dialog_cancel_definition(cx));

        Some(chrome::SidebarPanel::with_footer(
            text("shell.pdf-redact.title"),
            body.into_any_element(),
            actions,
        ))
    }
}

#[cfg(any(target_family = "wasm", test))]
fn pack_batch_redaction_zip(
    out: &BatchRedactionOutput,
    profile: &FoiLawProfile,
) -> Result<Vec<u8>, String> {
    let mut writer = ibis_ooxml::zip::Writer::new();
    let mut seen = std::collections::HashSet::new();
    let mut add_entry = |name: String, bytes: &[u8]| -> Result<(), String> {
        let candidate = if seen.contains(&name) {
            let (stem, ext) = match name.rsplit_once('.') {
                Some((s, e)) => (s.to_string(), format!(".{e}")),
                None => (name.clone(), String::new()),
            };
            let mut n = 2usize;
            loop {
                let next = format!("{stem}-{n}{ext}");
                if !seen.contains(&next) {
                    break next;
                }
                n += 1;
            }
        } else {
            name
        };
        seen.insert(candidate.clone());
        writer
            .add(
                &format!("redacted-batch/{candidate}"),
                ibis_ooxml::zip::EntryMeta::new(),
                bytes,
            )
            .map_err(|e| e.to_string())
    };

    for file in &out.files {
        if let Some(ref pdf) = file.redacted_pdf {
            add_entry(file.summary.redacted_filename.clone(), pdf)?;
        }
        if let Some(ref audit) = file.audit_json {
            add_entry(file.summary.audit_filename.clone(), audit.as_bytes())?;
        }
    }
    let summary_bytes = serde_json::to_vec_pretty(&out.summary).map_err(|e| e.to_string())?;
    add_entry("batch-summary.json".to_string(), &summary_bytes)?;
    let csv_bytes = render_foi_schedule_csv(&out.schedule_rows, profile);
    add_entry("non-disclosure-schedule.csv".to_string(), &csv_bytes)?;
    let md_text =
        render_foi_schedule_markdown("一括不開示箇所一覧表", &out.schedule_rows, profile);
    add_entry("non-disclosure-schedule.md".to_string(), md_text.as_bytes())?;
    let xlsx_bytes = build_foi_schedule_xlsx(&out.schedule_rows, profile)?;
    add_entry("non-disclosure-schedule.xlsx".to_string(), &xlsx_bytes)?;
    writer.finish().map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::{
        BatchRedactionConfig, FoiCandidate, FoiLawProfile, FoiRedactionRequest,
        execute_batch_pdf_redaction, execute_foi_redaction_pipeline, pack_batch_redaction_zip,
        parse_query_list, scan_foi_candidates, suggest_redacted_pdf_name,
    };
    use ibis_pdf::redaction::PiiPreset;

    #[test]
    fn batch_zip_contains_redacted_pdfs_audits_and_schedules() {
        let mut pdf = Vec::new();
        pdf.extend_from_slice(b"%PDF-1.4\n");
        let stream = "BT /F1 12 Tf 72 700 Td (Tel: 03-5555-1234) Tj ET\n";
        let objs = [
            "1 0 obj\n<</Type /Catalog /Pages 2 0 R>>\nendobj\n".to_string(),
            "2 0 obj\n<</Type /Pages /Kids [3 0 R] /Count 1>>\nendobj\n".to_string(),
            "3 0 obj\n<</Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources <</Font <</F1 4 0 R>>>> /Contents 5 0 R>>\nendobj\n".to_string(),
            "4 0 obj\n<</Type /Font /Subtype /Type1 /BaseFont /Courier>>\nendobj\n".to_string(),
            format!("5 0 obj\n<</Length {}>>\nstream\n{stream}endstream\nendobj\n", stream.len()),
        ];
        let mut offsets = Vec::new();
        for o in &objs {
            offsets.push(pdf.len());
            pdf.extend_from_slice(o.as_bytes());
        }
        let xref = pdf.len();
        pdf.extend_from_slice(
            format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes(),
        );
        for off in offsets {
            pdf.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
        }
        pdf.extend_from_slice(
            format!(
                "trailer\n<</Size {} /Root 1 0 R>>\nstartxref\n{xref}\n%%EOF\n",
                objs.len() + 1
            )
            .as_bytes(),
        );

        let profile = FoiLawProfile::jp_national_foi();
        let batch = execute_batch_pdf_redaction(
            &[("sample.pdf".to_string(), pdf)],
            &BatchRedactionConfig {
                presets: vec![PiiPreset::Phone],
                queries: Vec::new(),
                profile: profile.clone(),
                stamp_reason_labels: true,
                strip_classification_label: false,
                created_unix: 1_765_000_000,
            },
        );
        let zip_bytes = pack_batch_redaction_zip(&batch, &profile).unwrap();
        let archive = ibis_ooxml::zip::Archive::new(std::sync::Arc::from(zip_bytes)).unwrap();
        for expected in [
            "redacted-batch/sample-redacted.pdf",
            "redacted-batch/sample-redacted.audit.json",
            "redacted-batch/batch-summary.json",
            "redacted-batch/non-disclosure-schedule.csv",
            "redacted-batch/non-disclosure-schedule.md",
            "redacted-batch/non-disclosure-schedule.xlsx",
        ] {
            let entry = archive
                .entries()
                .iter()
                .find(|entry| entry.name == expected)
                .unwrap_or_else(|| panic!("missing {expected} in batch zip"));
            assert!(!archive.read(entry).unwrap().is_empty(), "{expected} empty");
        }
    }

    #[test]
    fn parses_keywords_and_strips_classification_prefix_from_suggested_name() {
        assert_eq!(
            parse_query_list("山田太郎、 03-1234-5678, 山田太郎\n秘密案件"),
            vec!["山田太郎", "03-1234-5678", "秘密案件"]
        );
        assert_eq!(
            suggest_redacted_pdf_name("【機２】議事録.pdf", true),
            "議事録-redacted.pdf"
        );
        assert_eq!(
            suggest_redacted_pdf_name("【機２】議事録.pdf", false),
            "【機２】議事録-redacted.pdf"
        );
        assert_eq!(
            suggest_redacted_pdf_name("【機２】予算案.xlsx", true),
            "予算案-redacted.pdf"
        );
        assert_eq!(
            suggest_redacted_pdf_name("令和8.4.1通知.docx", false),
            "令和8.4.1通知-redacted.pdf"
        );
        assert_eq!(
            suggest_redacted_pdf_name("計画書.jtd", false),
            "計画書-redacted.pdf"
        );
        assert_eq!(
            suggest_redacted_pdf_name("令和8.4.1通知", false),
            "令和8.4.1通知-redacted.pdf"
        );
    }

    #[test]
    fn foi_pipeline_redacts_verifies_stamps_reason_and_emits_privacy_safe_audit() {
        let mut pdf = Vec::new();
        pdf.extend_from_slice(b"%PDF-1.4\n");
        let stream = "BT /F1 12 Tf 72 740 Td (Case#99 TEL 03-5555-1234 bob@example.go.jp) Tj ET\n";
        let objs = [
            "1 0 obj\n<</Type /Catalog /Pages 2 0 R>>\nendobj\n".to_string(),
            "2 0 obj\n<</Type /Pages /Kids [3 0 R] /Count 1>>\nendobj\n".to_string(),
            "3 0 obj\n<</Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Resources <</Font <</F1 4 0 R>>>> /Contents 5 0 R>>\nendobj\n".to_string(),
            "4 0 obj\n<</Type /Font /Subtype /Type1 /BaseFont /Courier>>\nendobj\n".to_string(),
            format!("5 0 obj\n<</Length {}>>\nstream\n{stream}endstream\nendobj\n", stream.len()),
        ];
        let mut offsets = Vec::new();
        for o in &objs {
            offsets.push(pdf.len());
            pdf.extend_from_slice(o.as_bytes());
        }
        let xref = pdf.len();
        pdf.extend_from_slice(
            format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes(),
        );
        for off in offsets {
            pdf.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
        }
        pdf.extend_from_slice(
            format!(
                "trailer\n<</Size {} /Root 1 0 R>>\nstartxref\n{xref}\n%%EOF\n",
                objs.len() + 1
            )
            .as_bytes(),
        );

        let mut cands =
            scan_foi_candidates(&pdf, &[], &[PiiPreset::Phone, PiiPreset::Email]).unwrap();
        assert_eq!(cands.len(), 2);
        cands.push(FoiCandidate {
            page_1based: 1,
            rect: ibis_pdf::PdfRect {
                x0: 400.0,
                y0: 500.0,
                x1: 480.0,
                y1: 524.0,
            },
            matched_text: "Case#99".to_string(),
            category: "manual".to_string(),
            suggested_reason: "非開示".to_string(),
            context: "P.1 manual".to_string(),
        });

        let out = execute_foi_redaction_pipeline(&FoiRedactionRequest {
            pdf_bytes: &pdf,
            source_filename: "【機２】開示対象.pdf",
            output_filename: "開示対象-redacted.pdf",
            law_profile_id: "jp-national-foi",
            selected_candidates: &cands,
            default_reason_override: None,
            stamp_reason_labels: true,
            redact_form_xobjects: true,
            redact_images: true,
            strip_classification_label: false,
            created_unix: 1_765_000_000,
        })
        .unwrap();

        assert!(out.leak_check.is_clean());
        assert_eq!(out.boxes_applied, 3);
        assert_eq!(out.reason_labels_applied, 3);
        let audit_str = out.audit_json.to_string();
        assert!(!audit_str.contains("03-5555-1234"));
        assert!(!audit_str.contains("bob@example.go.jp"));
        assert_eq!(out.audit_json["law_profile"], "jp-national-foi");
        assert_eq!(out.audit_json["verification"]["verified_zero_leak"], true);
    }
}
