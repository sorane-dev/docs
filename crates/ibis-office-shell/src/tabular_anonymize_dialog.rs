// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Interactive Tabular Anonymization Modal Dialog (`ファイル > 表データの匿名化…`)
//! across Desktop (native) and Web/WASM (`docs.sorane.dev`, 100% browser-local execution).
//!
//! Operates directly on the open workbook (`Presentation` -> active/selected worksheet)
//! via [`ibis_formats::tabular_anonymize`], providing:
//! - Automatic detection of direct identifiers, quasi-identifiers, sensitive attributes,
//!   and Content DLP findings (zero raw cell values rendered in risk summaries or audits).
//! - Interactive `target_k` (`2`/`3`/`5`/`10`), `target_l` (`1`/`2`/`3`), `.xlsx`/`.csv`
//!   format selection, strict/recommended presets, and per-column click-to-cycle rules.
//! - Live `k`-anonymity / `l`-diversity / residual-DLP preview using a deterministic preview
//!   salt, and final export recomputed with a fresh CSPRNG ephemeral salt plus optional
//!   zero-PII / zero-salt `*.audit.json` (`sorane.docs.tabular_anonymization_audit.v1`).

use std::cell::RefCell;
use std::collections::BTreeMap;
#[cfg(not(target_family = "wasm"))]
use std::path::PathBuf;
use std::rc::Rc;

use gpui_kit::component::{Sizable as _, h_flex, v_flex};
use gpui_kit::*;
use ibis_formats::tabular_anonymize::{
    AnonymizeOptions, AnonymizeResult, ColumnRisk, ColumnRole, ColumnTransform,
    DetectedIdentifierKind, TabularDataset, TabularFormat, TabularRiskReport, anonymize_table,
    assess_table_risks, dataset_from_presentation, list_presentation_sheet_names, write_table_bytes,
};
use sha2::{Digest as _, Sha256};

use super::chrome;
use super::editor::BaseEditor;
use super::i18n::{format as tformat, text};
use super::palette::rgb;

const MEMORY_KEY: &str = "tabular_anonymize.dialog";

pub(crate) struct TabularAnonymizeDialogState {
    sheet_names: Vec<String>,
    active_sheet: String,
    dataset: TabularDataset,
    risk: TabularRiskReport,
    target_k: usize,
    target_l: usize,
    suppress_below_k: bool,
    write_audit_json: bool,
    export_format: TabularFormat,
    column_rules: BTreeMap<String, ColumnTransform>,
    preview: Result<AnonymizeResult, String>,
    sidebar: bool,
}

type Shared = Rc<RefCell<TabularAnonymizeDialogState>>;

/// Suggest a default anonymized output filename preserving stem and changing extension to `format`.
pub(crate) fn suggest_anonymized_filename(original: &str, format: TabularFormat) -> String {
    let trimmed = original.trim();
    let stem = match trimmed.rsplit_once('.') {
        Some((s, _)) if !s.trim().is_empty() => s.trim(),
        _ if !trimmed.is_empty() => trimmed,
        _ => "table",
    };
    let clean_stem = stem.strip_suffix("-anonymized").unwrap_or(stem);
    format!("{clean_stem}-anonymized.{}", format.extension())
}

/// Companion audit certificate filename for `output_name`.
pub(crate) fn audit_json_filename(output_name: &str) -> String {
    let trimmed = output_name.trim();
    match trimmed.rsplit_once('.') {
        Some((stem, _)) if !stem.is_empty() => format!("{stem}.audit.json"),
        _ if !trimmed.is_empty() => format!("{trimmed}.audit.json"),
        _ => "anonymized.audit.json".to_string(),
    }
}

fn transform_options_for_kind(kind: DetectedIdentifierKind) -> Vec<ColumnTransform> {
    match kind {
        DetectedIdentifierKind::EmployeeOrCustomerId => vec![
            ColumnTransform::Drop,
            ColumnTransform::Pseudonymize {
                prefix: Some("ID-".to_string()),
            },
            ColumnTransform::Mask {
                keep_prefix: 1,
                keep_suffix: 1,
                mask_char: Some('*'),
            },
            ColumnTransform::Keep,
        ],
        DetectedIdentifierKind::BirthDateOrDate => vec![
            ColumnTransform::DateYearOnly,
            ColumnTransform::DateYearMonth,
            ColumnTransform::Drop,
            ColumnTransform::Keep,
        ],
        DetectedIdentifierKind::PostalCode => vec![
            ColumnTransform::PostalPrefix { digits: 3 },
            ColumnTransform::Mask {
                keep_prefix: 3,
                keep_suffix: 0,
                mask_char: Some('*'),
            },
            ColumnTransform::Drop,
            ColumnTransform::Keep,
        ],
        DetectedIdentifierKind::Address => vec![
            ColumnTransform::PrefectureOnly,
            ColumnTransform::Drop,
            ColumnTransform::Redact { replacement: None },
            ColumnTransform::Keep,
        ],
        DetectedIdentifierKind::Age => vec![
            ColumnTransform::AgeBand { width: 10 },
            ColumnTransform::AgeBand { width: 20 },
            ColumnTransform::Drop,
            ColumnTransform::Keep,
        ],
        DetectedIdentifierKind::IncomeOrAmount => vec![
            ColumnTransform::Keep,
            ColumnTransform::NumericBucket { step: 1_000_000.0 },
            ColumnTransform::NumericBucket { step: 500_000.0 },
            ColumnTransform::Redact { replacement: None },
            ColumnTransform::Drop,
        ],
        DetectedIdentifierKind::MyNumber
        | DetectedIdentifierKind::CreditCard
        | DetectedIdentifierKind::BankAccount
        | DetectedIdentifierKind::Name
        | DetectedIdentifierKind::Email
        | DetectedIdentifierKind::Phone
        | DetectedIdentifierKind::CredentialOrSecret => vec![
            ColumnTransform::Drop,
            ColumnTransform::Redact { replacement: None },
            ColumnTransform::Mask {
                keep_prefix: 1,
                keep_suffix: 1,
                mask_char: Some('*'),
            },
            ColumnTransform::Pseudonymize {
                prefix: Some("ID-".to_string()),
            },
            ColumnTransform::Keep,
        ],
        DetectedIdentifierKind::Gender
        | DetectedIdentifierKind::OccupationOrDepartment
        | DetectedIdentifierKind::DiagnosisOrMedical
        | DetectedIdentifierKind::None => vec![
            ColumnTransform::Keep,
            ColumnTransform::Mask {
                keep_prefix: 1,
                keep_suffix: 1,
                mask_char: Some('*'),
            },
            ColumnTransform::Redact { replacement: None },
            ColumnTransform::Drop,
        ],
    }
}

fn transform_matches(a: &ColumnTransform, b: &ColumnTransform) -> bool {
    match (a, b) {
        (ColumnTransform::Keep, ColumnTransform::Keep)
        | (ColumnTransform::Drop, ColumnTransform::Drop)
        | (ColumnTransform::Redact { .. }, ColumnTransform::Redact { .. })
        | (ColumnTransform::Mask { .. }, ColumnTransform::Mask { .. })
        | (ColumnTransform::Pseudonymize { .. }, ColumnTransform::Pseudonymize { .. })
        | (ColumnTransform::DateYearOnly, ColumnTransform::DateYearOnly)
        | (ColumnTransform::DateYearMonth, ColumnTransform::DateYearMonth)
        | (ColumnTransform::PostalPrefix { .. }, ColumnTransform::PostalPrefix { .. })
        | (ColumnTransform::PrefectureOnly, ColumnTransform::PrefectureOnly) => true,
        (ColumnTransform::AgeBand { width: w1 }, ColumnTransform::AgeBand { width: w2 }) => w1 == w2,
        (ColumnTransform::NumericBucket { step: s1 }, ColumnTransform::NumericBucket { step: s2 }) => {
            (s1 - s2).abs() < 1.0
        }
        _ => false,
    }
}

/// Advance to the next appropriate anonymization transform when a user clicks a column rule badge.
pub(crate) fn cycle_column_transform(
    current: &ColumnTransform,
    kind: DetectedIdentifierKind,
) -> ColumnTransform {
    let options = transform_options_for_kind(kind);
    if options.is_empty() {
        return ColumnTransform::Keep;
    }
    if let Some(pos) = options.iter().position(|opt| transform_matches(current, opt)) {
        options[(pos + 1) % options.len()].clone()
    } else {
        options[0].clone()
    }
}

/// Map a [`ColumnTransform`] to its i18n label key.
pub(crate) fn transform_label_key(tf: &ColumnTransform) -> &'static str {
    match tf {
        ColumnTransform::Keep => "shell.anonymize.tf.keep",
        ColumnTransform::Drop => "shell.anonymize.tf.drop",
        ColumnTransform::Redact { .. } => "shell.anonymize.tf.redact",
        ColumnTransform::Mask { .. } => "shell.anonymize.tf.mask",
        ColumnTransform::Pseudonymize { .. } => "shell.anonymize.tf.pseudonymize",
        ColumnTransform::AgeBand { width: 20 } => "shell.anonymize.tf.age-band-20",
        ColumnTransform::AgeBand { .. } => "shell.anonymize.tf.age-band-10",
        ColumnTransform::DateYearOnly => "shell.anonymize.tf.date-year",
        ColumnTransform::DateYearMonth => "shell.anonymize.tf.date-ym",
        ColumnTransform::PostalPrefix { .. } => "shell.anonymize.tf.postal-prefix",
        ColumnTransform::PrefectureOnly => "shell.anonymize.tf.prefecture",
        ColumnTransform::NumericBucket { step } if *step >= 900_000.0 => {
            "shell.anonymize.tf.bucket-1m"
        }
        ColumnTransform::NumericBucket { .. } => "shell.anonymize.tf.bucket",
    }
}

/// Map a [`ColumnRole`] to its i18n label key.
pub(crate) fn role_label_key(role: ColumnRole) -> &'static str {
    match role {
        ColumnRole::DirectIdentifier => "shell.anonymize.role.direct",
        ColumnRole::QuasiIdentifier => "shell.anonymize.role.quasi",
        ColumnRole::SensitiveAttribute => "shell.anonymize.role.sensitive",
        ColumnRole::NonSensitive => "shell.anonymize.role.non-sensitive",
    }
}

pub(crate) fn recommended_rules_for_columns(
    columns: &[ColumnRisk],
) -> BTreeMap<String, ColumnTransform> {
    columns
        .iter()
        .map(|c| (c.header.clone(), c.recommended_transform.clone()))
        .collect()
}

pub(crate) fn strict_rules_for_columns(columns: &[ColumnRisk]) -> BTreeMap<String, ColumnTransform> {
    columns
        .iter()
        .map(|c| {
            let rule = match c.role {
                ColumnRole::DirectIdentifier => ColumnTransform::Drop,
                _ => match c.identifier_kind {
                    DetectedIdentifierKind::BirthDateOrDate => ColumnTransform::DateYearOnly,
                    DetectedIdentifierKind::PostalCode => ColumnTransform::PostalPrefix { digits: 3 },
                    DetectedIdentifierKind::Address => ColumnTransform::PrefectureOnly,
                    DetectedIdentifierKind::Age => ColumnTransform::AgeBand { width: 10 },
                    DetectedIdentifierKind::IncomeOrAmount => ColumnTransform::NumericBucket {
                        step: 1_000_000.0,
                    },
                    _ if !c.detected_dlp_categories.is_empty() => ColumnTransform::Drop,
                    _ => c.recommended_transform.clone(),
                },
            };
            (c.header.clone(), rule)
        })
        .collect()
}

/// Recompute the live preview using a deterministic non-export preview salt.
pub(crate) fn recompute_preview(
    dataset: &TabularDataset,
    target_k: usize,
    target_l: usize,
    suppress_below_k: bool,
    column_rules: &BTreeMap<String, ColumnTransform>,
) -> Result<AnonymizeResult, String> {
    let opts = AnonymizeOptions {
        target_k: target_k.max(1),
        target_l: target_l.max(1),
        suppress_below_k,
        salt: Some("preview".to_string()),
        quasi_identifier_columns: None,
        sensitive_columns: None,
        column_rules: column_rules.clone(),
    };
    anonymize_table(dataset, &opts)
}

/// Execute final anonymization with a fresh ephemeral CSPRNG salt (`salt: None`), encode output
/// bytes, and populate `audit.output_sha256`.
pub(crate) fn build_anonymized_export(
    dataset: &TabularDataset,
    target_k: usize,
    target_l: usize,
    suppress_below_k: bool,
    column_rules: &BTreeMap<String, ColumnTransform>,
    format: TabularFormat,
) -> Result<(Vec<u8>, AnonymizeResult), String> {
    let opts = AnonymizeOptions {
        target_k: target_k.max(1),
        target_l: target_l.max(1),
        suppress_below_k,
        salt: None,
        quasi_identifier_columns: None,
        sensitive_columns: None,
        column_rules: column_rules.clone(),
    };
    let mut res = anonymize_table(dataset, &opts)?;
    let bytes = write_table_bytes(&res.headers, &res.rows, format, &dataset.sheet_name)?;
    let digest: String = Sha256::digest(&bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    res.audit.output_sha256 = Some(digest);
    Ok((bytes, res))
}

fn status_pill(label: impl Into<SharedString>, good: bool, warn: bool) -> AnyElement {
    let (bg, border, fg) = if warn {
        (rgb(0xfef2f2), rgb(0xfca5a5), rgb(0x991b1b))
    } else if good {
        (rgb(0xecfdf5), rgb(0x6ee7b7), rgb(0x065f46))
    } else {
        (rgb(0xf3f4f6), rgb(0xe5e7eb), rgb(0x4b5563))
    };
    div()
        .px_2()
        .py(px(3.))
        .rounded(px(4.))
        .border_1()
        .text_xs()
        .bg(bg)
        .border_color(border)
        .text_color(fg)
        .font_weight(if warn || good {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::NORMAL
        })
        .child(label.into())
        .into_any_element()
}

fn role_badge(role: ColumnRole) -> AnyElement {
    let (bg, border, fg) = match role {
        ColumnRole::DirectIdentifier => (rgb(0xfef2f2), rgb(0xfca5a5), rgb(0x991b1b)),
        ColumnRole::QuasiIdentifier => (rgb(0xfffbeb), rgb(0xfcd34d), rgb(0x92400e)),
        ColumnRole::SensitiveAttribute => (rgb(0xf5f3ff), rgb(0xc4b5fd), rgb(0x5b21b6)),
        ColumnRole::NonSensitive => (rgb(0xf3f4f6), rgb(0xe5e7eb), rgb(0x4b5563)),
    };
    div()
        .px(px(6.))
        .py(px(2.))
        .rounded(px(4.))
        .border_1()
        .bg(bg)
        .border_color(border)
        .text_color(fg)
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .child(text(role_label_key(role)))
        .into_any_element()
}

impl TabularAnonymizeDialogState {
    fn refresh_preview(&mut self) {
        self.risk = assess_table_risks(&self.dataset, self.target_k, self.target_l, None, None)
            .unwrap_or_else(|_| self.risk.clone());
        self.preview = recompute_preview(
            &self.dataset,
            self.target_k,
            self.target_l,
            self.suppress_below_k,
            &self.column_rules,
        );
    }
}

impl BaseEditor {
    pub(crate) fn tabular_anonymize_dialog_is_open(&self) -> bool {
        self.tabular_anonymize_dialog_state().is_some()
    }

    fn tabular_anonymize_dialog_state(&self) -> Option<Shared> {
        self.document_memory
            .get::<Option<Shared>>(MEMORY_KEY)
            .flatten()
    }

    /// Open the Tabular Anonymization modal dialog (`ファイル > 表データの匿名化…`).
    pub fn open_tabular_anonymize_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.has_document {
            return;
        }
        if !self.is_workbook() {
            self.show_alert(
                text("shell.anonymize.title"),
                text("shell.anonymize.workbook-only"),
                cx,
            );
            return;
        }
        if self.tabular_anonymize_dialog_state().is_some() {
            return;
        }
        self.end_text_edit(window, cx);

        let pres = self.presentation();
        let sheet_names = list_presentation_sheet_names(pres);
        let active_hint = self.slide().name.clone().filter(|n| !n.trim().is_empty());
        let dataset = match dataset_from_presentation(pres, active_hint.as_deref(), 1)
            .or_else(|_| dataset_from_presentation(pres, None, 1))
        {
            Ok(ds) => ds,
            Err(err) => {
                self.show_alert(
                    text("shell.anonymize.title"),
                    tformat("shell.anonymize.read-failed", &[("error", &err)]).into(),
                    cx,
                );
                return;
            }
        };

        let target_k = 5;
        let target_l = 2;
        let suppress_below_k = true;
        let write_audit_json = true;
        let export_format = if self
            .file_name
            .as_deref()
            .and_then(|n| n.rsplit_once('.').map(|(_, ext)| ext))
            .is_some_and(|ext| {
                ext.eq_ignore_ascii_case("csv") || ext.eq_ignore_ascii_case("tsv")
            })
        {
            TabularFormat::Csv
        } else {
            TabularFormat::Xlsx
        };

        let risk = match assess_table_risks(&dataset, target_k, target_l, None, None) {
            Ok(rep) => rep,
            Err(err) => {
                self.show_alert(
                    text("shell.anonymize.title"),
                    tformat("shell.anonymize.read-failed", &[("error", &err)]).into(),
                    cx,
                );
                return;
            }
        };
        let column_rules = recommended_rules_for_columns(&risk.columns);
        let preview = recompute_preview(
            &dataset,
            target_k,
            target_l,
            suppress_below_k,
            &column_rules,
        );

        if self.dialog.active {
            self.close_dialog(window, cx);
        }
        let active_sheet = dataset.sheet_name.clone();
        let sidebar = self.sidebar_open;
        let state = Rc::new(RefCell::new(TabularAnonymizeDialogState {
            sheet_names,
            active_sheet,
            dataset,
            risk,
            target_k,
            target_l,
            suppress_below_k,
            write_audit_json,
            export_format,
            column_rules,
            preview,
            sidebar,
        }));
        self.document_memory.set(MEMORY_KEY, Some(state));
        self.sidebar_open = true;
        self.dialog = Default::default();
        cx.notify();
    }

    pub(crate) fn close_tabular_anonymize_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(state) = self.tabular_anonymize_dialog_state() {
            self.sidebar_open = state.borrow().sidebar;
        }
        self.tabular_anonymize_dialog_discard();
        self.dialog = Default::default();
        self.focus_handle.focus(window, cx);
        cx.notify();
    }

    pub(crate) fn tabular_anonymize_dialog_discard(&mut self) {
        self.document_memory.set(MEMORY_KEY, None::<Shared>);
    }

    fn switch_anonymize_sheet(&mut self, sheet_name: String, cx: &mut Context<Self>) {
        let dataset = match dataset_from_presentation(self.presentation(), Some(&sheet_name), 1) {
            Ok(ds) => ds,
            Err(err) => {
                self.show_alert(
                    text("shell.anonymize.title"),
                    tformat("shell.anonymize.read-failed", &[("error", &err)]).into(),
                    cx,
                );
                return;
            }
        };
        let Some(state_rc) = self.tabular_anonymize_dialog_state() else {
            return;
        };
        let (target_k, target_l, suppress_below_k) = {
            let st = state_rc.borrow();
            (st.target_k, st.target_l, st.suppress_below_k)
        };
        let Ok(risk) = assess_table_risks(&dataset, target_k, target_l, None, None) else {
            return;
        };
        let column_rules = recommended_rules_for_columns(&risk.columns);
        let preview = recompute_preview(
            &dataset,
            target_k,
            target_l,
            suppress_below_k,
            &column_rules,
        );
        let mut st = state_rc.borrow_mut();
        st.active_sheet = dataset.sheet_name.clone();
        st.dataset = dataset;
        st.risk = risk;
        st.column_rules = column_rules;
        st.preview = preview;
        drop(st);
        cx.notify();
    }

    fn export_anonymized_copy(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(state_rc) = self.tabular_anonymize_dialog_state() else {
            return;
        };
        let (dataset, target_k, target_l, suppress_below_k, write_audit_json, export_format, column_rules) = {
            let st = state_rc.borrow();
            (
                st.dataset.clone(),
                st.target_k,
                st.target_l,
                st.suppress_below_k,
                st.write_audit_json,
                st.export_format,
                st.column_rules.clone(),
            )
        };
        let source_name = self
            .file_name
            .as_ref()
            .map(|n| n.to_string())
            .unwrap_or_else(|| "table.xlsx".to_string());
        let suggested = suggest_anonymized_filename(&source_name, export_format);

        #[cfg(target_family = "wasm")]
        {
            match build_anonymized_export(
                &dataset,
                target_k,
                target_l,
                suppress_below_k,
                &column_rules,
                export_format,
            ) {
                Ok((out_bytes, res)) => {
                    let residual: usize = res.audit.residual_dlp_counts.values().sum();
                    let status_msg = tformat(
                        "shell.anonymize.saved",
                        &[
                            ("name", &suggested),
                            ("rows_out", &res.audit.rows_out.to_string()),
                            ("rows_in", &res.audit.rows_in.to_string()),
                            ("min_k", &res.audit.metrics_after.min_k.to_string()),
                            ("dlp", &residual.to_string()),
                        ],
                    );
                    let audit_download = write_audit_json
                        .then(|| {
                            serde_json::to_vec_pretty(&res.audit).ok().map(|b| {
                                (
                                    audit_json_filename(&suggested),
                                    "application/json".to_string(),
                                    b,
                                )
                            })
                        })
                        .flatten();
                    let mime = match export_format {
                        TabularFormat::Csv => "text/csv;charset=utf-8".to_string(),
                        TabularFormat::Xlsx => {
                            "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
                                .to_string()
                        }
                    };
                    self.close_tabular_anonymize_dialog(window, cx);
                    let status_after = status_msg.clone();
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
                        if let Some((aname, amime, abytes)) = audit_download {
                            let _ = self.download_gated(
                                aname,
                                amime,
                                abytes,
                                crate::host::LocalSaveKind::Export,
                                None,
                                window,
                                cx,
                            );
                        }
                        self.set_status(status_msg, cx);
                    }
                }
                Err(err) => {
                    self.show_alert(text("shell.anonymize.title"), err.into(), cx);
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

            self.close_tabular_anonymize_dialog(window, cx);
            let prompt = cx.prompt_for_new_path(&dir, Some(&suggested));
            cx.spawn_in(window, async move |this, cx| {
                let Ok(Ok(Some(dest))) = prompt.await else {
                    return;
                };
                let dest_name = dest
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or(suggested);
                let effective_format = TabularFormat::from_path(&dest).unwrap_or(export_format);
                match build_anonymized_export(
                    &dataset,
                    target_k,
                    target_l,
                    suppress_below_k,
                    &column_rules,
                    effective_format,
                )
                .and_then(|(out_bytes, res)| {
                    crate::save::write_replacing(&dest, &out_bytes).map_err(|e| e.to_string())?;
                    if write_audit_json
                        && let Ok(audit_bytes) = serde_json::to_vec_pretty(&res.audit)
                    {
                        let audit_path = dest.with_file_name(audit_json_filename(&dest_name));
                        crate::save::write_replacing(&audit_path, &audit_bytes)
                            .map_err(|e| e.to_string())?;
                    }
                    Ok(res)
                }) {
                    Ok(res) => {
                        let residual: usize = res.audit.residual_dlp_counts.values().sum();
                        let _ = this.update(cx, |this, cx| {
                            this.set_status(
                                tformat(
                                    "shell.anonymize.saved",
                                    &[
                                        ("name", &dest_name),
                                        ("rows_out", &res.audit.rows_out.to_string()),
                                        ("rows_in", &res.audit.rows_in.to_string()),
                                        ("min_k", &res.audit.metrics_after.min_k.to_string()),
                                        ("dlp", &residual.to_string()),
                                    ],
                                ),
                                cx,
                            );
                        });
                    }
                    Err(err) => {
                        let _ = this.update(cx, |this, cx| {
                            this.show_alert(text("shell.anonymize.title"), err.into(), cx);
                        });
                    }
                }
            })
            .detach();
        }
    }

    pub(crate) fn tabular_anonymize_dialog(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<chrome::SidebarPanel> {
        let state_rc = self.tabular_anonymize_dialog_state()?;
        let (
            sheet_names,
            active_sheet,
            columns,
            target_k,
            target_l,
            suppress_below_k,
            write_audit_json,
            export_format,
            column_rules,
            preview,
        ) = {
            let st = state_rc.borrow();
            (
                st.sheet_names.clone(),
                st.active_sheet.clone(),
                st.risk.columns.clone(),
                st.target_k,
                st.target_l,
                st.suppress_below_k,
                st.write_audit_json,
                st.export_format,
                st.column_rules.clone(),
                st.preview.clone(),
            )
        };

        let preview_summary = match &preview {
            Ok(res) => {
                let m = &res.audit.metrics_after;
                let residual_dlp: usize = res.audit.residual_dlp_counts.values().sum();
                let mut row = h_flex()
                    .gap_1()
                    .flex_wrap()
                    .child(status_pill(
                        tformat(
                            "shell.anonymize.badge.rows",
                            &[
                                ("in_rows", &res.audit.rows_in.to_string()),
                                ("out_rows", &res.audit.rows_out.to_string()),
                                ("suppressed", &res.audit.suppressed_rows.to_string()),
                            ],
                        ),
                        res.audit.rows_out > 0,
                        res.audit.rows_out == 0,
                    ))
                    .child(status_pill(
                        tformat(
                            "shell.anonymize.badge.k",
                            &[
                                ("min_k", &m.min_k.to_string()),
                                ("target_k", &m.target_k.to_string()),
                            ],
                        ),
                        m.satisfies_k_anonymity,
                        !m.satisfies_k_anonymity,
                    ));
                let l_badge = match m.min_l {
                    Some(l) => status_pill(
                        tformat(
                            "shell.anonymize.badge.l-some",
                            &[
                                ("min_l", &l.to_string()),
                                ("target_l", &m.target_l.to_string()),
                            ],
                        ),
                        m.satisfies_l_diversity,
                        !m.satisfies_l_diversity,
                    ),
                    None => status_pill(text("shell.anonymize.badge.l-none"), false, false),
                };
                row = row.child(l_badge).child(status_pill(
                    tformat(
                        "shell.anonymize.badge.dlp",
                        &[("count", &residual_dlp.to_string())],
                    ),
                    residual_dlp == 0,
                    residual_dlp > 0,
                ));
                row.into_any_element()
            }
            Err(err) => div()
                .text_xs()
                .text_color(rgb(0x991b1b))
                .child(SharedString::from(tformat(
                    "shell.anonymize.preview-error",
                    &[("error", err)],
                )))
                .into_any_element(),
        };

        let make_chip = |id: SharedString,
                         label: SharedString,
                         selected: bool| {
            div()
                .id(id)
                .px_2()
                .py(px(3.))
                .rounded(px(4.))
                .border_1()
                .cursor_pointer()
                .text_xs()
                .bg(if selected { rgb(0xe8f0fe) } else { rgb(0xffffff) })
                .border_color(if selected { rgb(0x1a73e8) } else { rgb(0xdadce0) })
                .text_color(if selected { rgb(0x1a73e8) } else { rgb(0x374151) })
                .font_weight(if selected {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::NORMAL
                })
                .child(label)
        };

        let mut k_row = h_flex().gap_1().items_center().child(
            div()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .child(text("shell.anonymize.target-k-label")),
        );
        for k_val in [2usize, 3, 5, 10] {
            k_row = k_row.child(
                make_chip(
                    SharedString::from(format!("anonymize-k-{k_val}")),
                    SharedString::from(format!("k={k_val}")),
                    target_k == k_val,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(st) = this.tabular_anonymize_dialog_state() {
                        let mut s = st.borrow_mut();
                        s.target_k = k_val;
                        s.refresh_preview();
                        cx.notify();
                    }
                })),
            );
        }

        let mut l_row = h_flex().gap_1().items_center().child(
            div()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .child(text("shell.anonymize.target-l-label")),
        );
        for l_val in [1usize, 2, 3] {
            l_row = l_row.child(
                make_chip(
                    SharedString::from(format!("anonymize-l-{l_val}")),
                    SharedString::from(format!("l={l_val}")),
                    target_l == l_val,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(st) = this.tabular_anonymize_dialog_state() {
                        let mut s = st.borrow_mut();
                        s.target_l = l_val;
                        s.refresh_preview();
                        cx.notify();
                    }
                })),
            );
        }

        let fmt_row = h_flex()
            .gap_1()
            .items_center()
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .child(text("shell.anonymize.format-label")),
            )
            .child(
                make_chip(
                    "anonymize-fmt-xlsx".into(),
                    ".xlsx".into(),
                    export_format == TabularFormat::Xlsx,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    if let Some(st) = this.tabular_anonymize_dialog_state() {
                        st.borrow_mut().export_format = TabularFormat::Xlsx;
                        cx.notify();
                    }
                })),
            )
            .child(
                make_chip(
                    "anonymize-fmt-csv".into(),
                    ".csv".into(),
                    export_format == TabularFormat::Csv,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    if let Some(st) = this.tabular_anonymize_dialog_state() {
                        st.borrow_mut().export_format = TabularFormat::Csv;
                        cx.notify();
                    }
                })),
            );

        let mut col_list = v_flex()
            .id("anonymize-columns-scroll")
            .max_h(px(230.))
            .overflow_y_scroll()
            .gap_1()
            .p_2()
            .rounded(px(6.))
            .border_1()
            .border_color(rgb(0xdadce0))
            .bg(rgb(0xfafafa));

        for (idx, col) in columns.iter().enumerate() {
            let current_tf = column_rules
                .get(&col.header)
                .cloned()
                .unwrap_or_else(|| col.recommended_transform.clone());
            let pct = (col.uniqueness_ratio * 100.0).round() as usize;
            let dlp_note: String = col
                .detected_dlp_categories
                .iter()
                .map(|(k, v)| format!("{k}:{v}"))
                .collect::<Vec<_>>()
                .join(", ");
            let header_name = col.header.clone();
            let col_kind = col.identifier_kind;

            col_list = col_list.child(
                h_flex()
                    .id(("anonymize-col-row", idx))
                    .justify_between()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py(px(5.))
                    .rounded(px(4.))
                    .border_1()
                    .border_color(rgb(0xe5e7eb))
                    .bg(rgb(0xffffff))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(px(2.))
                            .child(
                                h_flex()
                                    .gap_1()
                                    .items_center()
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .truncate()
                                            .child(SharedString::from(col.header.clone())),
                                    )
                                    .child(role_badge(col.role)),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(0x6b7280))
                                    .child(SharedString::from(if dlp_note.is_empty() {
                                        tformat(
                                            "shell.anonymize.column-stats",
                                            &[
                                                ("distinct", &col.distinct_count.to_string()),
                                                ("total", &col.non_empty_count.to_string()),
                                                ("pct", &pct.to_string()),
                                            ],
                                        )
                                    } else {
                                        format!(
                                            "{} · DLP: {dlp_note}",
                                            tformat(
                                                "shell.anonymize.column-stats",
                                                &[
                                                    ("distinct", &col.distinct_count.to_string()),
                                                    ("total", &col.non_empty_count.to_string()),
                                                    ("pct", &pct.to_string()),
                                                ],
                                            )
                                        )
                                    })),
                            ),
                    )
                    .child(
                        chrome::action_button(("anonymize-col-tf", idx))
                            .small()
                            .label(text(transform_label_key(&current_tf)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(st) = this.tabular_anonymize_dialog_state() {
                                    let mut s = st.borrow_mut();
                                    let next = {
                                        let cur = s
                                            .column_rules
                                            .get(&header_name)
                                            .unwrap_or(&current_tf);
                                        cycle_column_transform(cur, col_kind)
                                    };
                                    s.column_rules.insert(header_name.clone(), next);
                                    s.refresh_preview();
                                    cx.notify();
                                }
                            })),
                    ),
            );
        }

        let mut body = v_flex()
            .gap_2()
            .w(px(580.))
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(0x4b5563))
                    .child(text("shell.anonymize.intro")),
            );

        if sheet_names.len() > 1 {
            let mut sheet_row = h_flex().gap_1().flex_wrap().items_center().child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .child(text("shell.anonymize.sheet-label")),
            );
            for (i, sname) in sheet_names.iter().enumerate() {
                let target_sheet = sname.clone();
                let is_sel = *sname == active_sheet;
                sheet_row = sheet_row.child(
                    make_chip(
                        SharedString::from(format!("anonymize-sheet-{i}")),
                        SharedString::from(sname.clone()),
                        is_sel,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.switch_anonymize_sheet(target_sheet.clone(), cx);
                    })),
                );
            }
            body = body.child(sheet_row);
        }

        body = body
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
                            .child(text("shell.anonymize.summary-heading")),
                    )
                    .child(preview_summary)
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(0x6b7280))
                            .child(text("shell.anonymize.wasm-note")),
                    ),
            )
            .child(
                h_flex()
                    .justify_between()
                    .flex_wrap()
                    .gap_2()
                    .child(k_row)
                    .child(l_row)
                    .child(fmt_row),
            )
            .child(
                v_flex()
                    .gap(px(2.))
                    .child(chrome::checkbox_row(
                        "",
                        [chrome::Checkbox::new("anonymize-opt-suppress")
                            .label(text("shell.anonymize.opt-suppress"))
                            .checked(suppress_below_k)
                            .on_click(cx.listener(|this, on: &bool, _, cx| {
                                if let Some(st) = this.tabular_anonymize_dialog_state() {
                                    let mut s = st.borrow_mut();
                                    s.suppress_below_k = *on;
                                    s.refresh_preview();
                                    cx.notify();
                                }
                            }))],
                    ))
                    .child(chrome::checkbox_row(
                        "",
                        [chrome::Checkbox::new("anonymize-opt-audit")
                            .label(text("shell.anonymize.opt-audit"))
                            .checked(write_audit_json)
                            .on_click(cx.listener(|this, on: &bool, _, cx| {
                                if let Some(st) = this.tabular_anonymize_dialog_state() {
                                    st.borrow_mut().write_audit_json = *on;
                                    cx.notify();
                                }
                            }))],
                    )),
            )
            .child(
                h_flex()
                    .justify_between()
                    .items_center()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(text("shell.anonymize.columns-heading")),
                    )
                    .child(
                        h_flex()
                            .gap_1()
                            .child(
                                chrome::action_button("anonymize-preset-recommended")
                                    .small()
                                    .label(text("shell.anonymize.preset-recommended"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if let Some(st) = this.tabular_anonymize_dialog_state() {
                                            let mut s = st.borrow_mut();
                                            s.column_rules =
                                                recommended_rules_for_columns(&s.risk.columns);
                                            s.refresh_preview();
                                            cx.notify();
                                        }
                                    })),
                            )
                            .child(
                                chrome::action_button("anonymize-preset-strict")
                                    .small()
                                    .label(text("shell.anonymize.preset-strict"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if let Some(st) = this.tabular_anonymize_dialog_state() {
                                            let mut s = st.borrow_mut();
                                            s.column_rules =
                                                strict_rules_for_columns(&s.risk.columns);
                                            s.refresh_preview();
                                            cx.notify();
                                        }
                                    })),
                            ),
                    ),
            )
            .child(col_list);

        let actions = chrome::action_bar()
            .action(
                chrome::ActionDefinition::new(
                    "anonymize-export",
                    text("shell.anonymize.export"),
                    chrome::ActionButtonKind::Primary,
                )
                .on_click(cx.listener(|e, _, w, cx| e.export_anonymized_copy(w, cx))),
            )
            .action(chrome::dialog_cancel_definition(cx));

        Some(chrome::SidebarPanel::with_footer(
            text("shell.anonymize.title"),
            body.into_any_element(),
            actions,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::{
        audit_json_filename, build_anonymized_export, cycle_column_transform, recompute_preview,
        recommended_rules_for_columns, role_label_key, strict_rules_for_columns,
        suggest_anonymized_filename, transform_label_key,
    };
    use ibis_formats::tabular_anonymize::{
        ColumnRole, ColumnTransform, DetectedIdentifierKind, TabularDataset, TabularFormat,
        assess_table_risks,
    };
    use std::collections::BTreeMap;

    fn fixture_dataset() -> TabularDataset {
        TabularDataset {
            sheet_name: "名簿".into(),
            headers: vec![
                "職員ID".into(),
                "氏名".into(),
                "生年月日".into(),
                "郵便番号".into(),
                "住所".into(),
                "年齢".into(),
                "部署".into(),
                "傷病名".into(),
            ],
            rows: vec![
                vec![
                    "E001".into(),
                    "山田太郎".into(),
                    "昭和60年12月31日".into(),
                    "〒100-0001".into(),
                    "東京都千代田区霞が関1-1".into(),
                    "39歳".into(),
                    "総務課".into(),
                    "高血圧".into(),
                ],
                vec![
                    "E002".into(),
                    "佐藤花子".into(),
                    "1985-04-12".into(),
                    "100-0014".into(),
                    "東京都港区芝公園1-2".into(),
                    "38".into(),
                    "総務課".into(),
                    "糖尿病".into(),
                ],
                vec![
                    "E003".into(),
                    "鈴木一郎".into(),
                    "平成元年1月8日".into(),
                    "530-0001".into(),
                    "大阪府大阪市北区梅田1-1".into(),
                    "35歳".into(),
                    "福祉課".into(),
                    "花粉症".into(),
                ],
            ],
        }
    }

    #[test]
    fn filename_helpers_preserve_stem_and_audit_suffix() {
        assert_eq!(
            suggest_anonymized_filename("社員名簿.xlsx", TabularFormat::Xlsx),
            "社員名簿-anonymized.xlsx"
        );
        assert_eq!(
            suggest_anonymized_filename("members.v2.csv", TabularFormat::Csv),
            "members.v2-anonymized.csv"
        );
        assert_eq!(
            suggest_anonymized_filename("名簿-anonymized.xlsx", TabularFormat::Csv),
            "名簿-anonymized.csv"
        );
        assert_eq!(
            audit_json_filename("名簿-anonymized.xlsx"),
            "名簿-anonymized.audit.json"
        );
        assert_eq!(
            audit_json_filename("table"),
            "table.audit.json"
        );
    }

    #[test]
    fn column_transform_cycle_advances_and_maps_i18n_keys() {
        let mut tf = ColumnTransform::DateYearOnly;
        tf = cycle_column_transform(&tf, DetectedIdentifierKind::BirthDateOrDate);
        assert_eq!(tf, ColumnTransform::DateYearMonth);
        assert_eq!(transform_label_key(&tf), "shell.anonymize.tf.date-ym");

        tf = cycle_column_transform(&tf, DetectedIdentifierKind::BirthDateOrDate);
        assert_eq!(tf, ColumnTransform::Drop);
        assert_eq!(transform_label_key(&tf), "shell.anonymize.tf.drop");

        tf = cycle_column_transform(&tf, DetectedIdentifierKind::BirthDateOrDate);
        assert_eq!(tf, ColumnTransform::Keep);
        tf = cycle_column_transform(&tf, DetectedIdentifierKind::BirthDateOrDate);
        assert_eq!(tf, ColumnTransform::DateYearOnly);

        assert_eq!(
            role_label_key(ColumnRole::DirectIdentifier),
            "shell.anonymize.role.direct"
        );
        assert_eq!(
            role_label_key(ColumnRole::QuasiIdentifier),
            "shell.anonymize.role.quasi"
        );
        assert_eq!(
            role_label_key(ColumnRole::SensitiveAttribute),
            "shell.anonymize.role.sensitive"
        );
        assert_eq!(
            role_label_key(ColumnRole::NonSensitive),
            "shell.anonymize.role.non-sensitive"
        );
    }

    #[test]
    fn preview_and_export_produce_k_anonymous_bytes_with_ephemeral_salt() {
        let ds = fixture_dataset();
        let risk = assess_table_risks(&ds, 2, 2, None, None).unwrap();
        let rules = recommended_rules_for_columns(&risk.columns);
        assert_eq!(
            rules.get("氏名"),
            Some(&ColumnTransform::Drop)
        );
        assert_eq!(
            rules.get("住所"),
            Some(&ColumnTransform::PrefectureOnly)
        );

        let preview = recompute_preview(&ds, 2, 2, true, &rules).unwrap();
        assert_eq!(preview.audit.salt_mode, "caller_provided");
        assert_eq!(preview.audit.rows_in, 3);
        assert_eq!(preview.audit.rows_out, 2);
        assert_eq!(preview.audit.suppressed_rows, 1);
        assert!(preview.audit.metrics_after.satisfies_k_anonymity);
        assert!(preview.audit.metrics_after.satisfies_l_diversity);
        assert!(preview.audit.residual_dlp_counts.is_empty());

        let (xlsx_bytes, exported) = build_anonymized_export(
            &ds,
            2,
            2,
            true,
            &strict_rules_for_columns(&risk.columns),
            TabularFormat::Xlsx,
        )
        .unwrap();
        assert!(!xlsx_bytes.is_empty());
        assert_eq!(exported.audit.salt_mode, "ephemeral_csprng");
        assert!(exported.audit.output_sha256.is_some());
        assert!(exported.audit.passed_post_check);

        let mut custom = BTreeMap::new();
        custom.insert("部署".into(), ColumnTransform::Drop);
        let csv_res = build_anonymized_export(&ds, 2, 2, true, &custom, TabularFormat::Csv).unwrap();
        assert!(csv_res.0.starts_with(&[0xEF, 0xBB, 0xBF]));
    }
}
