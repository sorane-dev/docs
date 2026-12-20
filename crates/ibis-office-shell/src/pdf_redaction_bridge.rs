// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Thin shell bridge for launching the unified PDF redaction dialog (`ibis-office-pdf`)
//! from non-PDF documents (one-step Office → PDF conversion) and running folder/multi-file
//! batch FOI redaction.

#[cfg(not(target_family = "wasm"))]
use std::path::PathBuf;

use gpui_kit::{Context, Window};
#[cfg(not(target_family = "wasm"))]
use gpui_kit::PathPromptOptions;
use ibis_formats::foi_workflow::{
    BatchRedactionConfig, FoiLawProfile, execute_batch_pdf_redaction,
    render_foi_schedule_csv, render_foi_schedule_markdown, build_foi_schedule_xlsx,
};
#[cfg(any(target_family = "wasm", test))]
use ibis_formats::foi_workflow::BatchRedactionOutput;
use ibis_pdf::redaction::PiiPreset;

use crate::editor::BaseEditor;
use crate::format::with_format;
use crate::i18n::{format as tformat, text};

impl BaseEditor {
    /// Open the unified PDF redaction dialog for the currently open PDF, or convert
    /// a non-PDF document (`.docx`/`.xlsx`/`.pptx`/`.jtd`/`.md`) to PDF first and open
    /// the resulting PDF with the redaction dialog active.
    pub fn open_pdf_redaction_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.has_document {
            return;
        }
        if self.presentation().pdf_bytes.is_some() {
            with_format!(self, open_pdf_redaction(self, window, cx));
            return;
        }

        // One-step Office document -> PDF -> unified PDF redaction dialog.
        self.commit_pending_edit(window, cx);
        with_format!(self, prepare_print_or_export(self, cx));
        let closed = self.closed;
        let (stem, _) = self.name_parts();
        let pdf_name = if stem.is_empty() {
            "document.pdf".to_string()
        } else {
            format!("{stem}.pdf")
        };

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
                        Ok(bytes) => this.open_exported_pdf_for_redaction(pdf_name, bytes, window, cx),
                        Err(err) => this.show_alert(text("shell.pdf-redact.title"), err.into(), cx),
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
            let (orig_stem, orig_ext) = self.name_parts();
            let file_name = format!("{orig_stem}.{orig_ext}");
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
                            this.open_exported_pdf_for_redaction(pdf_name, web_pdf.bytes, window, cx);
                        }
                        Err(err) => this.show_alert(text("shell.pdf-redact.title"), err.into(), cx),
                    }
                });
            })
            .detach();
        }
    }

    fn open_exported_pdf_for_redaction(
        &mut self,
        pdf_name: String,
        bytes: Vec<u8>,
        #[cfg_attr(not(target_family = "wasm"), allow(unused_variables))]
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let opened = match crate::fixed_layout::open_any(&pdf_name, bytes) {
            Ok(opened) => opened,
            Err(err) => {
                self.show_alert(text("shell.pdf-redact.title"), err.into(), cx);
                return;
            }
        };
        let name: gpui_kit::SharedString = pdf_name.into();
        let setup = move |editor: &mut BaseEditor, window: &mut Window, cx: &mut Context<BaseEditor>| {
            editor.show_new(opened, name, window, cx);
            with_format!(editor, open_pdf_redaction(editor, window, cx));
        };
        #[cfg(target_family = "wasm")]
        if !crate::window_editors::has_window_factory(cx) {
            setup(self, window, cx);
            return;
        }
        if crate::window_editors::has_window_factory(cx) {
            crate::app::open_tab_or_window_with(cx, setup);
        } else {
            crate::app::open_window_with(cx, setup);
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
    use super::{BatchRedactionConfig, FoiLawProfile, execute_batch_pdf_redaction, pack_batch_redaction_zip};
    use ibis_pdf::redaction::PiiPreset;

    #[test]
    fn batch_zip_contains_redacted_pdfs_audits_and_schedules() {
        let mut pdf = Vec::new();
        pdf.extend_from_slice(b"%PDF-1.4\n");
        let stream = "BT /F1 12 Tf 72 700 Td (Tel: 03-5555-1234) Tj ET\n";
        let objs = [
            "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>".to_string(),
            format!("<< /Length {} >>\nstream\n{stream}endstream", stream.len()),
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_string(),
        ];
        let mut offsets = Vec::new();
        for (i, body) in objs.iter().enumerate() {
            offsets.push(pdf.len());
            pdf.extend_from_slice(format!("{} 0 obj\n{body}\nendobj\n", i + 1).as_bytes());
        }
        let xref = pdf.len();
        pdf.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes());
        for off in offsets {
            pdf.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
        }
        pdf.extend_from_slice(
            format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objs.len() + 1).as_bytes(),
        );
        let profile = FoiLawProfile::jp_national_foi();
        let config = BatchRedactionConfig {
            presets: vec![PiiPreset::Phone],
            queries: Vec::new(),
            profile: profile.clone(),
            stamp_reason_labels: true,
            strip_classification_label: false,
            created_unix: 1_760_000_000,
        };
        let out = execute_batch_pdf_redaction(&[("sample.pdf".to_string(), pdf)], &config);
        let zip_bytes = pack_batch_redaction_zip(&out, &profile).unwrap();
        let archive = ibis_ooxml::zip::Archive::new(std::sync::Arc::from(zip_bytes)).unwrap();
        let names: Vec<&str> = archive.entries().iter().map(|e| e.name.as_str()).collect();
        assert!(names.contains(&"redacted-batch/sample-redacted.pdf"));
        assert!(names.contains(&"redacted-batch/sample-redacted.audit.json"));
        assert!(names.contains(&"redacted-batch/batch-summary.json"));
        assert!(names.contains(&"redacted-batch/non-disclosure-schedule.csv"));
        assert!(names.contains(&"redacted-batch/non-disclosure-schedule.md"));
        assert!(names.contains(&"redacted-batch/non-disclosure-schedule.xlsx"));
    }
}
