// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Interactive modal dialog for Freedom of Information (情報公開) PDF redaction:
//! scans the open PDF with Japanese/ASCII PII presets and custom keywords, lets
//! the user review and toggle individual candidates, applies surgical glyph/Form/
//! Image XObject redaction, runs post-redaction zero-leak verification, stamps
//! optional white FOI non-disclosure reason codes (e.g. `5条1号`), and exports
//! a redacted copy plus an optional privacy-safe audit certificate JSON.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use gpui_kit::component::input::InputState;
use gpui_kit::component::{Sizable as _, h_flex, v_flex};
use gpui_kit::*;
use ibis_formats::classification_taxonomy::{ClassificationTaxonomy, strip_filename_prefix};
use ibis_formats::pdf_redaction::{decode_pdf_image_for_redaction, stamp_redaction_reason_labels};
use ibis_formats::sensitivity::{RemoveLabelOptions, remove_classification_label};
use ibis_pdf::page_ops::{RedactionBox, RedactionOptions, RedactionReport};
use ibis_pdf::redaction::{
    PiiPreset, RedactionCandidate, RedactionVerification, redact_boxes_with_decoder,
    scan_page_text_index_candidates, scan_redaction_candidates, scene_rect_to_pdf_rect,
    verify_redaction,
};
use sha2::{Digest, Sha256};

use super::chrome;
use super::editor::BaseEditor;
use super::i18n::{format as tformat, text};
use super::palette::rgb;

const MEMORY_KEY: &str = "pdf_redaction.dialog";

const ALL_PRESET_ITEMS: &[(PiiPreset, &str)] = &[
    (PiiPreset::MyNumber, "shell.pdf-redact.preset.my-number"),
    (PiiPreset::Phone, "shell.pdf-redact.preset.phone"),
    (PiiPreset::Email, "shell.pdf-redact.preset.email"),
    (PiiPreset::PostalCode, "shell.pdf-redact.preset.postal"),
    (PiiPreset::BankAccount, "shell.pdf-redact.preset.bank"),
    (PiiPreset::CorporateNumber, "shell.pdf-redact.preset.corp"),
    (PiiPreset::JpNameField, "shell.pdf-redact.preset.name"),
    (PiiPreset::JpAddressField, "shell.pdf-redact.preset.address"),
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

#[derive(Clone, Debug)]
struct CandidateItem {
    candidate: RedactionCandidate,
    selected: bool,
}

pub(crate) struct PdfRedactionDialogState {
    pdf_bytes: Vec<u8>,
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
    draw_mode: bool,
    drag_preview: Option<(usize, ibis_pdf::PdfRect)>,
    sidebar: bool,
}

type Shared = Rc<RefCell<PdfRedactionDialogState>>;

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

/// Suggest an output filename for a redacted disclosure copy (e.g. `計画-redacted.pdf`).
pub(crate) fn suggest_redacted_pdf_name(current_name: &str, strip_classification: bool) -> String {
    let base = if strip_classification {
        strip_filename_prefix(current_name, &ClassificationTaxonomy::builtin_default())
    } else {
        current_name.to_string()
    };
    let stem = base
        .strip_suffix(".pdf")
        .or_else(|| base.strip_suffix(".PDF"))
        .unwrap_or(&base);
    format!("{stem}-redacted.pdf")
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

pub(crate) struct FoiRedactionRequest<'a> {
    pub pdf_bytes: &'a [u8],
    pub source_filename: &'a str,
    pub output_filename: &'a str,
    pub selected_candidates: &'a [RedactionCandidate],
    pub default_reason_override: Option<&'a str>,
    pub stamp_reason_labels: bool,
    pub redact_form_xobjects: bool,
    pub redact_images: bool,
    pub strip_classification_label: bool,
    pub created_unix: i64,
}

pub(crate) struct FoiRedactionOutput {
    pub pdf_bytes: Vec<u8>,
    pub report: RedactionReport,
    pub verification: RedactionVerification,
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

    let mut boxes = Vec::with_capacity(req.selected_candidates.len());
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
        boxes.push(rbox);
    }

    let opts = RedactionOptions {
        strip_metadata: true,
        draw_black_box: true,
        redact_form_xobjects: req.redact_form_xobjects,
        redact_images: req.redact_images,
    };

    let (mut redacted, report) = redact_boxes_with_decoder(
        &working,
        &boxes,
        opts,
        Some(&decode_pdf_image_for_redaction),
    )
    .map_err(|e| e.to_string())?;

    // Verify zero leaks BEFORE stamping white reason labels on top of the black boxes.
    let qrefs: Vec<&str> = forbidden_queries.iter().map(String::as_str).collect();
    let verification = verify_redaction(&redacted, &boxes, &qrefs).map_err(|e| e.to_string())?;
    if !verification.verified_zero_leak {
        return Err(format!(
            "post-redaction leak verification failed (remaining queries: {}, remaining box hits: {})",
            verification.remaining_query_hits.len(),
            verification.remaining_box_text.len()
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
        "source_filename": req.source_filename,
        "source_sha256": source_sha256,
        "output_filename": req.output_filename,
        "output_sha256": output_sha256,
        "redacted_pages": report.redacted_pages,
        "removed_text_ops": report.removed_text_ops,
        "removed_glyphs": report.removed_glyphs,
        "removed_annots": report.removed_annots,
        "redacted_form_xobjects": report.redacted_form_xobjects,
        "redacted_images": report.redacted_images,
        "boxes_applied": report.boxes_applied,
        "reason_labels_applied": reason_labels_applied,
        "strip_metadata": true,
        "classification_stripped": classification_stripped,
        "verification": {
            "verified_zero_leak": verification.verified_zero_leak,
            "metadata_stripped": verification.metadata_stripped,
            "pages_verified": verification.pages_verified,
        },
        "entries": audit_entries,
    });

    Ok(FoiRedactionOutput {
        pdf_bytes: redacted,
        report,
        verification,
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
        "jp_name_field" => text("shell.pdf-redact.preset.name"),
        "jp_address_field" => text("shell.pdf-redact.preset.address"),
        "manual" => text("shell.pdf-redact.category.manual"),
        _ => text("shell.pdf-redact.category.query"),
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
        let pdf_rect = scene_rect_to_pdf_rect(norm, page_info);
        let page_1 = page_info.index + 1;
        let label = format!("{:.0}×{:.0} pt", norm.width(), norm.height());
        let ctx = format!(
            "P.{page_1} ({:.0}, {:.0})–({:.0}, {:.0})",
            norm.x0, norm.y0, norm.x1, norm.y1
        );
        {
            let mut s = st.borrow_mut();
            s.drag_preview = None;
            s.candidates.push(CandidateItem {
                candidate: RedactionCandidate {
                    page_1based: page_1,
                    rect: pdf_rect,
                    matched_text: label,
                    category: "manual".to_string(),
                    suggested_reason: "非開示".to_string(),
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
        let (presets, queries) = {
            let s = st.borrow();
            let raw_q = s.queries_input.read(cx).value().to_string();
            (s.selected_presets.clone(), parse_query_list(&raw_q))
        };
        let qrefs: Vec<&str> = queries.iter().map(String::as_str).collect();
        let found = scan_page_text_index_candidates(page_info, text_index, &qrefs, &presets);
        let mut added = 0usize;
        {
            let mut s = st.borrow_mut();
            for cand in found {
                let dup = s.candidates.iter().any(|existing| {
                    existing.candidate.page_1based == cand.page_1based
                        && (existing.candidate.rect.x0 - cand.rect.x0).abs() < 2.0
                        && (existing.candidate.rect.y0 - cand.rect.y0).abs() < 2.0
                        && (existing.candidate.rect.x1 - cand.rect.x1).abs() < 2.0
                        && (existing.candidate.rect.y1 - cand.rect.y1).abs() < 2.0
                });
                if !dup {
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

    /// Open the interactive FOI PDF redaction modal dialog for the currently open PDF.
    pub fn open_pdf_redaction_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.has_document {
            return;
        }
        if self.pdf_redaction_dialog_state().is_some() {
            self.pdf_redaction_set_draw_mode(false, window, cx);
            return;
        }
        let Some(pdf_bytes) = self.presentation().pdf_bytes.as_deref().map(|b| b.to_vec()) else {
            self.show_alert(
                text("shell.pdf-redact.title"),
                text("shell.pdf-redact.pdf-only"),
                cx,
            );
            return;
        };
        self.end_text_edit(window, cx);
        if self.dialog.active {
            self.close_dialog(window, cx);
        }

        let queries_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(text("shell.pdf-redact.queries-placeholder"))
        });
        let reason_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(text("shell.pdf-redact.reason-placeholder"))
        });

        let selected_presets = PiiPreset::ALL_PII.to_vec();
        let (candidates, scan_error) =
            match scan_redaction_candidates(&pdf_bytes, None, &[], &selected_presets) {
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
                Err(e) => (Vec::new(), Some(e.to_string())),
            };

        let sidebar = self.sidebar_open;
        let state = Rc::new(RefCell::new(PdfRedactionDialogState {
            pdf_bytes,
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
        let (mut candidates, scan_error) =
            match scan_redaction_candidates(&pdf_bytes, None, &qrefs, &presets) {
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
                Err(e) => (Vec::new(), Some(e.to_string())),
            };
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

    fn export_redacted_pdf(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(state_rc) = self.pdf_redaction_dialog_state() else {
            return;
        };
        let (
            pdf_bytes,
            selected_candidates,
            reason_override,
            stamp_reason_labels,
            redact_form_xobjects,
            redact_images,
            strip_classification_label,
            write_audit_json,
        ) = {
            let st = state_rc.borrow();
            let selected: Vec<RedactionCandidate> = st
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
                selected,
                r_opt,
                st.stamp_reason_labels,
                st.redact_form_xobjects,
                st.redact_images,
                st.strip_classification_label,
                st.write_audit_json,
            )
        };

        let source_name = self
            .current_file_name_str()
            .unwrap_or_else(|| "document.pdf".to_string());
        let suggested = suggest_redacted_pdf_name(&source_name, strip_classification_label);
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
            let now_unix = time::OffsetDateTime::now_utc().unix_timestamp();
            let req = FoiRedactionRequest {
                pdf_bytes: &pdf_bytes,
                source_filename: &source_name,
                output_filename: &dest_name,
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
                    let count_str = out.report.boxes_applied.to_string();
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

    pub(crate) fn pdf_redaction_dialog(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<chrome::SidebarPanel> {
        let state_rc = self.pdf_redaction_dialog_state()?;
        let state = state_rc.borrow();
        if state.draw_mode {
            return None;
        }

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
        drop(state);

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

        // 3. Candidate preview list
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
            .max_h(px(190.))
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
                                                .text_xs()
                                                .text_color(rgb(0x6b7280))
                                                .child(reason),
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
                                                    if let Some(st) = this.pdf_redaction_dialog_state() {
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
                    .child(
                        chrome::action_button("pdf-redact-draw-page")
                            .small()
                            .label(text("shell.pdf-redact.draw-on-page"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.pdf_redaction_set_draw_mode(true, window, cx);
                            })),
                    )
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

        // 4. FOI options & reason override
        let body = v_flex()
            .gap_3()
            .w(px(540.))
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(0x4b5563))
                    .child(text("shell.pdf-redact.intro")),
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
            .child(v_flex().gap_1().child(select_bar).child(cand_list))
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

#[cfg(test)]
mod tests {
    use super::{
        FoiRedactionRequest, execute_foi_redaction_pipeline, parse_query_list,
        suggest_redacted_pdf_name,
    };
    use ibis_pdf::redaction::{PiiPreset, scan_redaction_candidates};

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
            scan_redaction_candidates(&pdf, None, &[], &[PiiPreset::Phone, PiiPreset::Email])
                .unwrap();
        assert_eq!(cands.len(), 2);
        // Add a manual box whose display caption happens to match unredacted text ("Case#99"):
        // manual boxes must NOT be treated as forbidden text queries.
        cands.push(ibis_pdf::redaction::RedactionCandidate {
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
            selected_candidates: &cands,
            default_reason_override: None,
            stamp_reason_labels: true,
            redact_form_xobjects: true,
            redact_images: true,
            strip_classification_label: false,
            created_unix: 1_765_000_000,
        })
        .unwrap();

        assert!(out.verification.verified_zero_leak);
        assert_eq!(out.report.boxes_applied, 3);
        assert_eq!(out.reason_labels_applied, 3);
        let audit_str = out.audit_json.to_string();
        assert!(!audit_str.contains("03-5555-1234"));
        assert!(!audit_str.contains("bob@example.go.jp"));
        assert_eq!(out.audit_json["verification"]["verified_zero_leak"], true);
    }
}
