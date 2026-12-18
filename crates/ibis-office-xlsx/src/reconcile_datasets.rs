// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
//! Panel for registering, inspecting, and unregistering external reconciliation datasets
//! (Digital Agency ABR `town` and Japan Post `utf_ken_all`) used by `SORANE.FIELDMATCH`.

use crate::ext::*;
use crate::shell::{
    chrome::{ActionButtonKind, ActionDefinition, SidebarPanel, action_bar},
    editor::BaseEditor,
    i18n::text,
};
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::*;
use ibis_doc_model::external_reconcile::{
    ExternalDatasetKind, ExternalDatasetStatus, ExternalReconcileRegistry, ProvenanceOverrides,
};

pub(crate) struct ReconcileDatasetsPanel {
    pub(crate) message: Option<String>,
}

fn dataset_title_key(kind: ExternalDatasetKind) -> &'static str {
    match kind {
        ExternalDatasetKind::AbrTown => "xlsx.reconcile-datasets.abr-title",
        ExternalDatasetKind::JapanPostUtfKenAll => "xlsx.reconcile-datasets.postal-title",
        ExternalDatasetKind::CorporateNumber => "xlsx.reconcile-datasets.corporate-title",
        ExternalDatasetKind::NameDictionary => "xlsx.reconcile-datasets.name-title",
        ExternalDatasetKind::VariantCluster => "xlsx.reconcile-datasets.variant-title",
        ExternalDatasetKind::PhoneMunicipality => "xlsx.reconcile-datasets.phone-title",
    }
}

fn format_bytes(bytes: usize) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

fn status_section(
    status: &ExternalDatasetStatus,
    cx: &mut Context<BaseEditor>,
) -> AnyElement {
    let kind = status.kind;
    let id_prefix = kind.as_str();
    let mut card = v_flex()
        .gap_1()
        .p(px(10.))
        .rounded(px(6.))
        .border_1()
        .border_color(cx.theme().border)
        .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(text(dataset_title_key(kind))));

    if !status.registered {
        card = card.child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(text("xlsx.reconcile-datasets.not-registered")),
        );
    } else {
        let state_label = if let Some(err) = &status.error {
            format!("{}: {err}", text("xlsx.reconcile-datasets.error"))
        } else if status.loaded {
            let mode = status.lookup_mode.unwrap_or("in-memory");
            let mut parts = vec![format!("{} ({mode})", text("xlsx.reconcile-datasets.loaded"))];
            if let Some(count) = status.record_count {
                parts.push(format!("{count} {}", text("xlsx.reconcile-datasets.records")));
            }
            if let Some(ms) = status.load_duration_ms {
                parts.push(format!("{ms} ms"));
            }
            if let Some(mem) = status.estimated_memory_bytes
                && mem > 0
            {
                parts.push(format_bytes(mem));
            }
            parts.join(" · ")
        } else {
            let fmt = status.format.map(|f| f.as_str()).unwrap_or("csv");
            format!("{} ({fmt})", text("xlsx.reconcile-datasets.registered-lazy"))
        };
        card = card.child(div().text_xs().child(state_label));

        if let Some(prov) = &status.provenance {
            let mut prov_box = v_flex()
                .gap_0p5()
                .pt(px(4.))
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(format!("{}: {}", text("xlsx.reconcile-datasets.source"), prov.source_name)),
                );
            if let Some(path) = &prov.path {
                prov_box = prov_box.child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(format!("{}: {path}", text("xlsx.reconcile-datasets.path"))),
                );
            }
            if let Some(ver) = &prov.version {
                prov_box = prov_box.child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(format!("{}: {ver}", text("xlsx.reconcile-datasets.version"))),
                );
            }
            prov_box = prov_box
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(format!("{}: {}", text("xlsx.reconcile-datasets.url"), prov.source_url)),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(format!("{}: {}", text("xlsx.reconcile-datasets.license"), prov.license)),
                );
            let sha_text = prov
                .sha256
                .clone()
                .unwrap_or_else(|| text("xlsx.reconcile-datasets.sha-pending").to_string());
            prov_box = prov_box.child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(format!("SHA-256: {sha_text}")),
            );
            card = card.child(prov_box);
        }
    }

    let mut actions = h_flex().gap_2().pt(px(4.)).child(
        action_bar().action(
            ActionDefinition::new(format!("reconcile-select-{id_prefix}"), "", ActionButtonKind::Primary)
                .label(text("xlsx.reconcile-datasets.select-file"))
                .on_click(cx.listener(move |e, _, w, cx| e.pick_reconcile_dataset(kind, w, cx))),
        ),
    );
    if status.registered {
        actions = actions.child(
            action_bar().action(
                ActionDefinition::new(format!("reconcile-clear-{id_prefix}"), "", ActionButtonKind::Normal)
                    .label(text("xlsx.reconcile-datasets.unregister"))
                    .on_click(cx.listener(move |e, _, _w, cx| e.clear_reconcile_dataset(kind, cx))),
            ),
        );
    }
    card.child(actions).into_any_element()
}

#[ibis_office_macros::editor_ext(ReconcileDatasets)]
impl BaseEditor {
    pub fn open_reconcile_datasets_panel(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.commit_cell_edit(cx);
        let s = self.wb_mut();
        s.custom_format = None;
        s.page_setup = false;
        s.names = None;
        s.validation = None;
        s.find = None;
        s.link = None;
        s.conditional_edit = None;
        s.sort_edit = None;
        s.close_settings();
        s.panels.reconcile_datasets = Some(ReconcileDatasetsPanel { message: None });
        self.sidebar_open = true;
        cx.notify();
    }

    pub(crate) fn pick_reconcile_dataset(
        &mut self,
        kind: ExternalDatasetKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        #[cfg(not(target_family = "wasm"))]
        {
            let picked = cx.prompt_for_paths(PathPromptOptions {
                files: true,
                directories: false,
                filters: vec![
                    gpui_kit::PathFilter {
                        label: text(dataset_title_key(kind)),
                        extensions: vec![
                            "csv".into(),
                            "parquet".into(),
                            "sqlite".into(),
                            "sqlite3".into(),
                            "db".into(),
                        ],
                    },
                    crate::shell::open_filters::all_files_filter(),
                ],
                multiple: false,
                prompt: Some(text(dataset_title_key(kind)).to_string().into()),
            });
            cx.spawn_in(window, async move |this, cx| {
                let Ok(Ok(Some(paths))) = picked.await else { return };
                let Some(path) = paths.into_iter().next() else { return };
                let result = ExternalReconcileRegistry::global().register_path(
                    kind,
                    None,
                    path,
                    None,
                    ProvenanceOverrides::default(),
                );
                this.update(cx, |this, cx| {
                    let msg = match result {
                        Ok(_) => text("xlsx.reconcile-datasets.registered-msg").to_string(),
                        Err(e) => e,
                    };
                    if let Some(panel) = this.wb_mut().panels.reconcile_datasets.as_mut() {
                        panel.message = Some(msg);
                    }
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
        #[cfg(target_family = "wasm")]
        {
            cx.spawn_in(window, async move |this, cx| {
                let Ok(files) = crate::web::pick_files(".csv,.parquet").await else { return };
                let Some((name, data)) = files.into_iter().next() else { return };
                let is_parquet = name.to_ascii_lowercase().ends_with(".parquet")
                    || data.starts_with(b"PAR1");
                let format = if is_parquet {
                    ibis_doc_model::external_reconcile::ExternalDatasetFormat::Parquet
                } else {
                    ibis_doc_model::external_reconcile::ExternalDatasetFormat::Csv
                };
                let result = ExternalReconcileRegistry::global().register_bytes(
                    kind,
                    format,
                    data,
                    name,
                    ProvenanceOverrides::default(),
                );
                this.update(cx, |this, cx| {
                    let msg = match result {
                        Ok(_) => text("xlsx.reconcile-datasets.registered-msg").to_string(),
                        Err(e) => e,
                    };
                    if let Some(panel) = this.wb_mut().panels.reconcile_datasets.as_mut() {
                        panel.message = Some(msg);
                    }
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
    }

    pub(crate) fn clear_reconcile_dataset(&mut self, kind: ExternalDatasetKind, cx: &mut Context<Self>) {
        ExternalReconcileRegistry::global().unregister(kind);
        if let Some(panel) = self.wb_mut().panels.reconcile_datasets.as_mut() {
            panel.message = Some(text("xlsx.reconcile-datasets.unregistered-msg").to_string());
        }
        cx.notify();
    }

    pub(crate) fn reconcile_datasets_panel(&mut self, cx: &mut Context<Self>) -> Option<SidebarPanel> {
        let p = self.sheet_state()?.panels.reconcile_datasets.as_ref()?;
        let statuses = ExternalReconcileRegistry::global().all_statuses();
        let mut body = v_flex().gap_2().px(px(18.)).py(px(8.)).child(
            div()
                .text_sm()
                .child(text("xlsx.reconcile-datasets.explanation")),
        );
        if let Some(msg) = &p.message {
            body = body.child(
                div()
                    .text_xs()
                    .text_color(cx.theme().accent_foreground)
                    .child(msg.clone()),
            );
        }
        for status in &statuses {
            body = body.child(status_section(status, cx));
        }
        let footer = action_bar().action(
            ActionDefinition::new("reconcile-datasets-close", "", ActionButtonKind::Normal)
                .label(text("_shell.close"))
                .on_click(cx.listener(|e, _, w, cx| e.close_dialog(w, cx))),
        );
        Some(SidebarPanel::with_footer(
            text("xlsx.reconcile-datasets.title"),
            body.into_any_element(),
            footer,
        ))
    }
}
