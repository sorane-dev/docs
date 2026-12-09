// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Interactive Pre-Submission Risk Inspection & Sanitize Modal Dialog (`doc_inspect_risks`
//! + `doc_sanitize`) for OOXML documents (`.docx`, `.xlsx`, `.pptx`) across both
//! Desktop (native) and Web/WASM (`docs.sorane.dev`, 100% browser-local execution).

use std::cell::RefCell;
#[cfg(not(target_family = "wasm"))]
use std::path::PathBuf;
use std::rc::Rc;

use gpui_kit::component::{Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use ibis_formats::sanitize::{
    RiskReport, SanitizeOptions, SanitizeResult, inspect_ooxml_risks, sanitize_ooxml,
};

use super::chrome;
use super::editor::BaseEditor;
use super::i18n::{format as tformat, text};
use super::palette::rgb;

const MEMORY_KEY: &str = "sanitize.dialog";

pub(crate) struct SanitizeDialogState {
    ooxml_bytes: Vec<u8>,
    report: RiskReport,
    opts: SanitizeOptions,
    sidebar: bool,
}

type Shared = Rc<RefCell<SanitizeDialogState>>;

/// Suggest a sanitized output filename (e.g. `計画.docx` -> `計画-sanitized.docx`).
pub(crate) fn suggest_sanitized_filename(current_name: &str) -> String {
    if let Some((stem, ext)) = current_name.rsplit_once('.')
        && !stem.is_empty()
    {
        return format!("{stem}-sanitized.{ext}");
    }
    format!("{current_name}-sanitized.docx")
}

/// Pre-select remediation toggles tailored to the risks actually detected in `report`.
pub(crate) fn initial_options_for_report(report: &RiskReport) -> SanitizeOptions {
    SanitizeOptions {
        strip_metadata: true,
        remove_comments: true,
        remove_hidden_sheets: true,
        remove_hidden_rows_cols: report.hidden_rows_count > 0 || report.hidden_cols_count > 0,
        accept_tracked_changes: true,
        remove_speaker_notes: report.speaker_notes_count > 0,
        strip_image_provenance: report.c2pa_images_count > 0,
        preserve_sensitivity_metadata: true,
        crop_images_irreversibly: report.cropped_images_count > 0,
        remove_pivot_caches: !report.pivot_cache_parts.is_empty(),
        remove_embedded_objects: !report.embedded_parts.is_empty(),
        remove_hidden_slides: !report.hidden_slides.is_empty(),
        remove_off_slide_objects: report.off_slide_objects_count > 0,
        remove_thumbnails_and_printer_settings: true,
        remove_external_links_and_connections: !report.external_link_parts.is_empty()
            || !report.hidden_defined_names.is_empty(),
    }
}

/// Enable every sanitization hardening toggle while keeping sensitivity label preservation.
pub(crate) fn strict_sanitize_options(preserve_sensitivity_metadata: bool) -> SanitizeOptions {
    SanitizeOptions {
        strip_metadata: true,
        remove_comments: true,
        remove_hidden_sheets: true,
        remove_hidden_rows_cols: true,
        accept_tracked_changes: true,
        remove_speaker_notes: true,
        strip_image_provenance: true,
        preserve_sensitivity_metadata,
        crop_images_irreversibly: true,
        remove_pivot_caches: true,
        remove_embedded_objects: true,
        remove_hidden_slides: true,
        remove_off_slide_objects: true,
        remove_thumbnails_and_printer_settings: true,
        remove_external_links_and_connections: true,
    }
}

/// Total discrete action count reported by `sanitize_ooxml` for concise status summaries.
pub(crate) fn total_cleaned_items(res: &SanitizeResult) -> usize {
    res.cleared_metadata_fields
        + res.removed_comment_parts
        + res.removed_hidden_sheets
        + res.removed_hidden_rows
        + res.removed_hidden_cols
        + res.accepted_tracked_changes
        + res.removed_speaker_notes
        + res.stripped_image_provenance_count
        + res.cropped_images_count
        + res.removed_pivot_caches
        + res.removed_embedded_objects
        + res.removed_hidden_slides
        + res.removed_off_slide_objects
        + res.removed_thumbnails_and_printer_settings
        + res.removed_external_links
}

fn risk_badge(label: impl Into<SharedString>, detected: bool) -> AnyElement {
    div()
        .px_2()
        .py(px(3.))
        .rounded(px(4.))
        .border_1()
        .text_xs()
        .bg(if detected { rgb(0xfef2f2) } else { rgb(0xf3f4f6) })
        .border_color(if detected { rgb(0xfca5a5) } else { rgb(0xe5e7eb) })
        .text_color(if detected { rgb(0x991b1b) } else { rgb(0x4b5563) })
        .font_weight(if detected {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::NORMAL
        })
        .child(label.into())
        .into_any_element()
}

impl BaseEditor {
    pub(crate) fn sanitize_dialog_is_open(&self) -> bool {
        self.sanitize_dialog_state().is_some()
    }

    fn sanitize_dialog_state(&self) -> Option<Shared> {
        self.document_memory
            .get::<Option<Shared>>(MEMORY_KEY)
            .flatten()
    }

    /// Open the pre-submission OOXML Risk Inspection & Sanitize modal dialog (`ファイル > 送信前リスク検査とサニタイズ…`).
    pub fn open_sanitize_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.has_document {
            return;
        }
        if self.sanitize_dialog_state().is_some() {
            return;
        }
        if self.kind() == ibis_formats::Kind::Pdf {
            self.show_alert(
                text("shell.sanitize.title"),
                text("shell.sanitize.use-pdf-redact"),
                cx,
            );
            return;
        }
        self.end_text_edit(window, cx);
        let bytes = match self.current_bytes() {
            Ok(b) => b,
            Err(err) => {
                self.show_alert(text("shell.sanitize.title"), err.into(), cx);
                return;
            }
        };
        let report = match inspect_ooxml_risks(&bytes) {
            Ok(rep) => rep,
            Err(err) => {
                self.show_alert(
                    text("shell.sanitize.title"),
                    tformat("shell.sanitize.unsupported", &[("error", &err)]).into(),
                    cx,
                );
                return;
            }
        };

        if self.dialog.active {
            self.close_dialog(window, cx);
        }
        let opts = initial_options_for_report(&report);
        let sidebar = self.sidebar_open;
        let state = Rc::new(RefCell::new(SanitizeDialogState {
            ooxml_bytes: bytes,
            report,
            opts,
            sidebar,
        }));
        self.document_memory.set(MEMORY_KEY, Some(state));
        self.sidebar_open = true;
        self.dialog = Default::default();
        cx.notify();
    }

    pub(crate) fn close_sanitize_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(state) = self.sanitize_dialog_state() {
            self.sidebar_open = state.borrow().sidebar;
        }
        self.sanitize_dialog_discard();
        self.dialog = Default::default();
        self.focus_handle.focus(window, cx);
        cx.notify();
    }

    pub(crate) fn sanitize_dialog_discard(&mut self) {
        self.document_memory.set(MEMORY_KEY, None::<Shared>);
    }

    fn export_sanitized_copy(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(state_rc) = self.sanitize_dialog_state() else {
            return;
        };
        let (bytes, opts) = {
            let st = state_rc.borrow();
            (st.ooxml_bytes.clone(), st.opts)
        };
        let source_name = self
            .current_file_name_str()
            .unwrap_or_else(|| "document.docx".to_string());
        let suggested = suggest_sanitized_filename(&source_name);

        #[cfg(target_family = "wasm")]
        {
            match sanitize_ooxml(&bytes, opts) {
                Ok((out_bytes, res)) => {
                    let count = total_cleaned_items(&res).to_string();
                    let status_msg = tformat(
                        "shell.sanitize.saved",
                        &[("name", &suggested), ("count", &count)],
                    );
                    let status_after = status_msg.clone();
                    let mime = crate::web::mime_for_file_name(&suggested).to_string();
                    self.close_sanitize_dialog(window, cx);
                    let waiting = self.download_gated(
                        suggested,
                        mime,
                        out_bytes,
                        crate::host::LocalSaveKind::Export,
                        Some(Box::new(move |this, _window, cx| {
                            this.set_status(status_after, cx);
                        })),
                        window,
                        cx,
                    );
                    if !waiting {
                        self.set_status(status_msg, cx);
                    }
                }
                Err(err) => {
                    self.show_alert(text("shell.sanitize.title"), err.into(), cx);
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

            self.close_sanitize_dialog(window, cx);
            let prompt = cx.prompt_for_new_path(&dir, Some(&suggested));
            cx.spawn_in(window, async move |this, cx| {
                let Ok(Ok(Some(dest))) = prompt.await else {
                    return;
                };
                let dest_name = dest
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or(suggested);
                match sanitize_ooxml(&bytes, opts).and_then(|(out_bytes, res)| {
                    std::fs::write(&dest, &out_bytes).map_err(|e| e.to_string())?;
                    Ok(res)
                }) {
                    Ok(res) => {
                        let count = total_cleaned_items(&res).to_string();
                        let _ = this.update(cx, |this, cx| {
                            this.set_status(
                                tformat(
                                    "shell.sanitize.saved",
                                    &[("name", &dest_name), ("count", &count)],
                                ),
                                cx,
                            );
                        });
                    }
                    Err(err) => {
                        let _ = this.update(cx, |this, cx| {
                            this.show_alert(text("shell.sanitize.title"), err.into(), cx);
                        });
                    }
                }
            })
            .detach();
        }
    }

    pub(crate) fn sanitize_dialog(&self, cx: &mut Context<Self>) -> Option<chrome::SidebarPanel> {
        let state_rc = self.sanitize_dialog_state()?;
        let (report, opts) = {
            let st = state_rc.borrow();
            (st.report.clone(), st.opts)
        };

        let meta_found = report.metadata.creator.is_some()
            || report.metadata.last_modified_by.is_some()
            || report.metadata.company.is_some()
            || report.metadata.manager.is_some()
            || report.metadata.has_custom_props;
        let hidden_excel_count =
            report.hidden_sheets.len() + report.hidden_rows_count + report.hidden_cols_count;
        let ext_count = report.external_link_parts.len() + report.hidden_defined_names.len();

        let badges = h_flex()
            .gap_1()
            .flex_wrap()
            .child(risk_badge(
                tformat(
                    "shell.sanitize.badge.metadata",
                    &[("flag", &if meta_found { "!" } else { "0" })],
                ),
                meta_found,
            ))
            .child(risk_badge(
                tformat(
                    "shell.sanitize.badge.comments",
                    &[("count", &report.comments_count.to_string())],
                ),
                report.comments_count > 0,
            ))
            .child(risk_badge(
                tformat(
                    "shell.sanitize.badge.tracked",
                    &[("count", &report.tracked_changes_count.to_string())],
                ),
                report.tracked_changes_count > 0,
            ))
            .child(risk_badge(
                tformat(
                    "shell.sanitize.badge.hidden-excel",
                    &[("count", &hidden_excel_count.to_string())],
                ),
                hidden_excel_count > 0,
            ))
            .child(risk_badge(
                tformat(
                    "shell.sanitize.badge.hidden-slides",
                    &[("count", &report.hidden_slides.len().to_string())],
                ),
                !report.hidden_slides.is_empty(),
            ))
            .child(risk_badge(
                tformat(
                    "shell.sanitize.badge.off-slide",
                    &[("count", &report.off_slide_objects_count.to_string())],
                ),
                report.off_slide_objects_count > 0,
            ))
            .child(risk_badge(
                tformat(
                    "shell.sanitize.badge.cropped",
                    &[("count", &report.cropped_images_count.to_string())],
                ),
                report.cropped_images_count > 0,
            ))
            .child(risk_badge(
                tformat(
                    "shell.sanitize.badge.pivot-ole",
                    &[(
                        "count",
                        &(report.pivot_cache_parts.len() + report.embedded_parts.len())
                            .to_string(),
                    )],
                ),
                !report.pivot_cache_parts.is_empty() || !report.embedded_parts.is_empty(),
            ))
            .child(risk_badge(
                tformat(
                    "shell.sanitize.badge.thumb-ext",
                    &[(
                        "count",
                        &(usize::from(report.has_thumbnail)
                            + report.printer_settings_parts.len()
                            + ext_count)
                            .to_string(),
                    )],
                ),
                report.has_thumbnail || !report.printer_settings_parts.is_empty() || ext_count > 0,
            ))
            .child(risk_badge(
                tformat(
                    "shell.sanitize.badge.notes",
                    &[("count", &report.speaker_notes_count.to_string())],
                ),
                report.speaker_notes_count > 0,
            ))
            .child(risk_badge(
                tformat(
                    "shell.sanitize.badge.pii",
                    &[("count", &report.pii_findings.len().to_string())],
                ),
                !report.pii_findings.is_empty(),
            ));

        let mut pii_list = v_flex().gap(px(2.));
        for finding in report.pii_findings.iter().take(6) {
            pii_list = pii_list.child(
                div()
                    .text_xs()
                    .text_color(rgb(0x991b1b))
                    .child(SharedString::from(format!(
                        "[{}] {} ({})",
                        finding.kind, finding.masked_preview, finding.location
                    ))),
            );
        }

        let make_toggle =
            |id: &'static str,
             key: &'static str,
             checked: bool,
             apply: fn(&mut SanitizeOptions, bool)| {
                chrome::checkbox_row(
                    "",
                    [chrome::Checkbox::new(id)
                        .label(text(key))
                        .checked(checked)
                        .on_click(cx.listener(move |e, on: &bool, _, cx| {
                            if let Some(st) = e.sanitize_dialog_state() {
                                apply(&mut st.borrow_mut().opts, *on);
                                cx.notify();
                            }
                        }))],
                )
            };

        let body = v_flex()
            .gap_2()
            .w(px(540.))
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(0x4b5563))
                    .child(text("shell.sanitize.intro")),
            )
            .child(
                v_flex()
                    .gap_1()
                    .p_2()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(rgb(0xdadce0))
                    .bg(rgb(0xfafafa))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(text("shell.sanitize.findings-heading")),
                    )
                    .child(badges)
                    .when(!report.pii_findings.is_empty(), |d| {
                        d.child(
                            div()
                                .text_xs()
                                .text_color(rgb(0x6b7280))
                                .child(text("shell.sanitize.pii-hint")),
                        )
                        .child(pii_list)
                    }),
            )
            .child(
                h_flex()
                    .justify_between()
                    .items_center()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(text("shell.sanitize.options-heading")),
                    )
                    .child(
                        chrome::action_button("sanitize-strict-all")
                            .small()
                            .label(text("shell.sanitize.select-strict"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(st) = this.sanitize_dialog_state() {
                                    let mut s = st.borrow_mut();
                                    s.opts = strict_sanitize_options(
                                        s.opts.preserve_sensitivity_metadata,
                                    );
                                    cx.notify();
                                }
                            })),
                    ),
            )
            .child(
                v_flex()
                    .id("sanitize-options-scroll")
                    .max_h(px(280.))
                    .overflow_y_scroll()
                    .gap(px(2.))
                    .child(make_toggle(
                        "sanitize-opt-meta",
                        "shell.sanitize.opt-metadata",
                        opts.strip_metadata,
                        |o, v| o.strip_metadata = v,
                    ))
                    .child(make_toggle(
                        "sanitize-opt-comments",
                        "shell.sanitize.opt-comments",
                        opts.remove_comments,
                        |o, v| o.remove_comments = v,
                    ))
                    .child(make_toggle(
                        "sanitize-opt-tracked",
                        "shell.sanitize.opt-tracked",
                        opts.accept_tracked_changes,
                        |o, v| o.accept_tracked_changes = v,
                    ))
                    .child(make_toggle(
                        "sanitize-opt-hidden-sheets",
                        "shell.sanitize.opt-hidden-sheets",
                        opts.remove_hidden_sheets,
                        |o, v| o.remove_hidden_sheets = v,
                    ))
                    .child(make_toggle(
                        "sanitize-opt-hidden-rc",
                        "shell.sanitize.opt-hidden-rows-cols",
                        opts.remove_hidden_rows_cols,
                        |o, v| o.remove_hidden_rows_cols = v,
                    ))
                    .child(make_toggle(
                        "sanitize-opt-crop",
                        "shell.sanitize.opt-crop-images",
                        opts.crop_images_irreversibly,
                        |o, v| o.crop_images_irreversibly = v,
                    ))
                    .child(make_toggle(
                        "sanitize-opt-hidden-slides",
                        "shell.sanitize.opt-hidden-slides",
                        opts.remove_hidden_slides,
                        |o, v| o.remove_hidden_slides = v,
                    ))
                    .child(make_toggle(
                        "sanitize-opt-off-slide",
                        "shell.sanitize.opt-off-slide",
                        opts.remove_off_slide_objects,
                        |o, v| o.remove_off_slide_objects = v,
                    ))
                    .child(make_toggle(
                        "sanitize-opt-notes",
                        "shell.sanitize.opt-speaker-notes",
                        opts.remove_speaker_notes,
                        |o, v| o.remove_speaker_notes = v,
                    ))
                    .child(make_toggle(
                        "sanitize-opt-pivot",
                        "shell.sanitize.opt-pivot-caches",
                        opts.remove_pivot_caches,
                        |o, v| o.remove_pivot_caches = v,
                    ))
                    .child(make_toggle(
                        "sanitize-opt-embedded",
                        "shell.sanitize.opt-embedded",
                        opts.remove_embedded_objects,
                        |o, v| o.remove_embedded_objects = v,
                    ))
                    .child(make_toggle(
                        "sanitize-opt-thumbs",
                        "shell.sanitize.opt-thumbs-printer",
                        opts.remove_thumbnails_and_printer_settings,
                        |o, v| o.remove_thumbnails_and_printer_settings = v,
                    ))
                    .child(make_toggle(
                        "sanitize-opt-extlinks",
                        "shell.sanitize.opt-external-links",
                        opts.remove_external_links_and_connections,
                        |o, v| o.remove_external_links_and_connections = v,
                    ))
                    .child(make_toggle(
                        "sanitize-opt-c2pa",
                        "shell.sanitize.opt-image-provenance",
                        opts.strip_image_provenance,
                        |o, v| o.strip_image_provenance = v,
                    ))
                    .child(make_toggle(
                        "sanitize-opt-preserve-sens",
                        "shell.sanitize.opt-preserve-sensitivity",
                        opts.preserve_sensitivity_metadata,
                        |o, v| o.preserve_sensitivity_metadata = v,
                    )),
            );

        let actions = chrome::action_bar()
            .action(
                chrome::ActionDefinition::new(
                    "sanitize-export",
                    text("shell.sanitize.export"),
                    chrome::ActionButtonKind::Primary,
                )
                .on_click(cx.listener(|e, _, w, cx| e.export_sanitized_copy(w, cx))),
            )
            .action(chrome::dialog_cancel_definition(cx));

        Some(chrome::SidebarPanel::with_footer(
            text("shell.sanitize.title"),
            body.into_any_element(),
            actions,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::{
        initial_options_for_report, strict_sanitize_options, suggest_sanitized_filename,
        total_cleaned_items,
    };
    use ibis_formats::sanitize::{RiskReport, SanitizeResult};

    #[test]
    fn suggests_sanitized_copy_names_preserving_extension() {
        assert_eq!(
            suggest_sanitized_filename("事業計画.docx"),
            "事業計画-sanitized.docx"
        );
        assert_eq!(
            suggest_sanitized_filename("budget.v2.xlsx"),
            "budget.v2-sanitized.xlsx"
        );
    }

    #[test]
    fn initial_options_preselect_detected_blind_spots_and_preserve_labels() {
        let rep = RiskReport {
            cropped_images_count: 2,
            hidden_slides: vec![3],
            off_slide_objects_count: 1,
            pivot_cache_parts: vec!["xl/pivotCache/pivotCacheDefinition1.xml".into()],
            ..Default::default()
        };
        let opts = initial_options_for_report(&rep);
        assert!(opts.strip_metadata);
        assert!(opts.preserve_sensitivity_metadata);
        assert!(opts.remove_thumbnails_and_printer_settings);
        assert!(opts.crop_images_irreversibly);
        assert!(opts.remove_hidden_slides);
        assert!(opts.remove_off_slide_objects);
        assert!(opts.remove_pivot_caches);
        assert!(!opts.remove_embedded_objects);

        let strict = strict_sanitize_options(true);
        assert!(strict.crop_images_irreversibly);
        assert!(strict.remove_external_links_and_connections);
        assert!(strict.preserve_sensitivity_metadata);

        let res = SanitizeResult {
            cleared_metadata_fields: 3,
            cropped_images_count: 2,
            removed_hidden_slides: 1,
            ..Default::default()
        };
        assert_eq!(total_cleaned_items(&res), 6);
    }
}
