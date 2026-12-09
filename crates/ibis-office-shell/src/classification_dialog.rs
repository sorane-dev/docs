// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Interactive modal dialog for configuring tag-driven document sensitivity
//! classification, handling restrictions, distribution scope/purpose, owner/contact,
//! visual label placement, and optional recommended filename prefixing.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use gpui_kit::component::input::InputState;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use ibis_formats::classification_taxonomy::{
    ClassificationTaxonomy, TagCategory, TagDefinition, builtin_profile,
};
use ibis_formats::sensitivity::{
    ApplyLabelOptions, LabelPlacement, SensitivityLabel, apply_classification_to_presentation,
    parse_tag_list, remove_classification_from_presentation,
};

use super::chrome;
use super::editor::BaseEditor;
use super::i18n::{format as tformat, text};
use super::palette::rgb;

const MEMORY_KEY: &str = "classification.dialog";

pub(crate) struct ClassificationDialogState {
    discovered_file: Option<PathBuf>,
    discovered_taxonomy: Option<ClassificationTaxonomy>,
    selected_profile: String,
    selected_tags: Vec<String>,
    custom_tags_input: Entity<InputState>,
    scope_input: Entity<InputState>,
    purpose_input: Entity<InputState>,
    notice_input: Entity<InputState>,
    owner_input: Entity<InputState>,
    contact_input: Entity<InputState>,
    valid_until_input: Entity<InputState>,
    placement: LabelPlacement,
    show_on_cover: bool,
    apply_filename_prefix: bool,
    sidebar: bool,
}

type Shared = Rc<RefCell<ClassificationDialogState>>;

fn active_taxonomy_for(
    profile: &str,
    discovered: Option<&ClassificationTaxonomy>,
) -> ClassificationTaxonomy {
    if let Some(custom) = discovered
        && profile.eq_ignore_ascii_case(&custom.profile)
    {
        return custom.clone();
    }
    let mut base = builtin_profile(profile).unwrap_or_else(ClassificationTaxonomy::builtin_default);
    if let Some(custom) = discovered {
        base.merge_from(custom);
    }
    base
}

fn toggle_tag_in_list(
    selected: &mut Vec<String>,
    tag: &TagDefinition,
    taxonomy: &ClassificationTaxonomy,
) {
    if let Some(pos) = selected
        .iter()
        .position(|t| t.eq_ignore_ascii_case(&tag.label))
    {
        selected.remove(pos);
        return;
    }
    // Confidentiality tiers are mutually exclusive; selecting a new confidentiality tag replaces
    // any previously selected confidentiality tag so a document never carries conflicting tiers.
    if tag.category == TagCategory::Confidentiality {
        selected.retain(|existing| {
            taxonomy
                .find_tag(existing)
                .is_none_or(|def| def.category != TagCategory::Confidentiality)
        });
        selected.insert(0, tag.label.clone());
    } else {
        selected.push(tag.label.clone());
    }
}

fn build_label_from_inputs(
    profile: &str,
    selected_tags: &[String],
    custom_tags_raw: &str,
    scope: &str,
    purpose: &str,
    notice: &str,
    owner: &str,
    contact: &str,
    valid_until: &str,
    taxonomy: &ClassificationTaxonomy,
) -> Option<SensitivityLabel> {
    let mut tags: Vec<String> = selected_tags
        .iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    for extra in parse_tag_list(custom_tags_raw) {
        if !tags.iter().any(|existing| existing == &extra) {
            tags.push(extra);
        }
    }
    let clean = |s: &str| {
        let trimmed = s.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_string())
    };
    let scope = clean(scope);
    let purpose = clean(purpose);
    let notice = clean(notice);
    let owner = clean(owner);
    let contact = clean(contact);
    let valid_until = clean(valid_until);

    if tags.is_empty() && scope.is_none() && purpose.is_none() && notice.is_none() {
        return None;
    }

    let profile_opt = (!profile.trim().is_empty() && profile != "default").then_some(profile);
    let mut label = if !tags.is_empty() {
        SensitivityLabel::from_tags(tags, profile_opt, Some(taxonomy))
    } else {
        let mut lbl = SensitivityLabel::from_name("社内限り");
        lbl.profile = profile_opt.map(str::to_string);
        lbl.resolve_with_taxonomy(taxonomy);
        lbl
    };
    label.distribution_scope = scope;
    label.distribution_purpose = purpose;
    label.handling_notice = notice;
    label.owner = owner;
    label.contact = contact;
    label.valid_until = valid_until;
    Some(label)
}

fn split_known_and_custom_tags(
    label: &SensitivityLabel,
    taxonomy: &ClassificationTaxonomy,
) -> (Vec<String>, String) {
    let mut known = Vec::new();
    let mut custom = Vec::new();
    let inputs = label.effective_tag_inputs();
    for raw in inputs {
        if let Some(def) = taxonomy.find_tag(&raw) {
            if !known.iter().any(|k| k == &def.label) {
                known.push(def.label.clone());
            }
        } else if !raw.trim().is_empty() && !custom.iter().any(|c| c == raw.trim()) {
            custom.push(raw.trim().to_string());
        }
    }
    (known, custom.join(", "))
}

fn initial_profile_for(
    existing: Option<&SensitivityLabel>,
    discovered: Option<&ClassificationTaxonomy>,
) -> String {
    if let Some(lbl) = existing
        && let Some(prof) = lbl.profile.as_deref().map(str::trim).filter(|s| !s.is_empty())
    {
        if discovered.is_some_and(|d| d.profile.eq_ignore_ascii_case(prof)) {
            return discovered.unwrap().profile.clone();
        }
        if let Some(builtin) = builtin_profile(prof) {
            return builtin.profile;
        }
    }
    if let Some(custom) = discovered {
        return custom.profile.clone();
    }
    if let Some(lbl) = existing {
        for tag in lbl.effective_tag_inputs() {
            if ibis_formats::classification_taxonomy::profile_nco_gov()
                .find_tag(&tag)
                .is_some()
            {
                return "nco-gov".to_string();
            }
            if ibis_formats::classification_taxonomy::profile_tlp()
                .find_tag(&tag)
                .is_some()
            {
                return "tlp".to_string();
            }
        }
    }
    "corporate".to_string()
}

impl BaseEditor {
    pub(crate) fn classification_dialog_is_open(&self) -> bool {
        self.classification_dialog_state().is_some()
    }

    fn classification_dialog_state(&self) -> Option<Shared> {
        self.document_memory
            .get::<Option<Shared>>(MEMORY_KEY)
            .flatten()
    }

    /// Open the interactive classification & handling tag dialog (from the status bar pill
    /// or `File > Classification & Handling Label…`).
    pub fn open_classification_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.has_document || self.classification_dialog_state().is_some() {
            return;
        }
        self.end_text_edit(window, cx);
        if self.dialog.active {
            self.close_dialog(window, cx);
        }

        #[cfg(not(target_family = "wasm"))]
        let discovered = ClassificationTaxonomy::discover_for_dir(
            self.path.as_deref().and_then(|p| p.parent()),
        );
        #[cfg(target_family = "wasm")]
        let discovered: Option<(PathBuf, ClassificationTaxonomy)> = None;

        let (discovered_file, discovered_taxonomy) = match discovered {
            Some((path, tax)) => (Some(path), Some(tax)),
            None => (None, None),
        };

        let existing = self.sensitivity_label.clone();
        let selected_profile =
            initial_profile_for(existing.as_ref(), discovered_taxonomy.as_ref());
        let taxonomy = active_taxonomy_for(&selected_profile, discovered_taxonomy.as_ref());

        let (selected_tags, custom_tags_val) = match existing.as_ref() {
            Some(lbl) => split_known_and_custom_tags(lbl, &taxonomy),
            None => (Vec::new(), String::new()),
        };

        let make_input = |initial: Option<&str>, window: &mut Window, cx: &mut Context<Self>| {
            let val = initial.unwrap_or("").to_string();
            cx.new(|cx| InputState::new(window, cx).default_value(val))
        };

        let state = ClassificationDialogState {
            discovered_file,
            discovered_taxonomy,
            selected_profile,
            selected_tags,
            custom_tags_input: make_input(Some(&custom_tags_val), window, cx),
            scope_input: make_input(
                existing.as_ref().and_then(|l| l.distribution_scope.as_deref()),
                window,
                cx,
            ),
            purpose_input: make_input(
                existing
                    .as_ref()
                    .and_then(|l| l.distribution_purpose.as_deref()),
                window,
                cx,
            ),
            notice_input: make_input(
                existing.as_ref().and_then(|l| l.handling_notice.as_deref()),
                window,
                cx,
            ),
            owner_input: make_input(existing.as_ref().and_then(|l| l.owner.as_deref()), window, cx),
            contact_input: make_input(
                existing.as_ref().and_then(|l| l.contact.as_deref()),
                window,
                cx,
            ),
            valid_until_input: make_input(
                existing.as_ref().and_then(|l| l.valid_until.as_deref()),
                window,
                cx,
            ),
            placement: LabelPlacement::Auto,
            show_on_cover: true,
            apply_filename_prefix: false,
            sidebar: self.sidebar_open,
        };

        self.document_memory
            .set(MEMORY_KEY, Some(Rc::new(RefCell::new(state))));
        self.sidebar_open = true;
        self.dialog = Default::default();
        cx.notify();
    }

    pub(crate) fn close_classification_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(state) = self.classification_dialog_state() {
            self.sidebar_open = state.borrow().sidebar;
        }
        self.classification_dialog_discard();
        self.dialog = Default::default();
        self.focus_handle.focus(window, cx);
        cx.notify();
    }

    pub(crate) fn classification_dialog_discard(&mut self) {
        self.document_memory
            .set(MEMORY_KEY, None::<Shared>);
    }

    pub(crate) fn current_file_name_str(&self) -> Option<String> {
        #[cfg(not(target_family = "wasm"))]
        if let Some(name) = self
            .path
            .as_ref()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .filter(|s| !s.is_empty())
        {
            return Some(name);
        }
        self.file_name
            .as_ref()
            .map(|n| n.to_string())
            .filter(|s| !s.is_empty())
    }

    fn build_preview_label(
        state: &ClassificationDialogState,
        cx: &App,
    ) -> (ClassificationTaxonomy, Option<SensitivityLabel>) {
        let taxonomy = active_taxonomy_for(
            &state.selected_profile,
            state.discovered_taxonomy.as_ref(),
        );
        let label = build_label_from_inputs(
            &state.selected_profile,
            &state.selected_tags,
            state.custom_tags_input.read(cx).value().as_ref(),
            state.scope_input.read(cx).value().as_ref(),
            state.purpose_input.read(cx).value().as_ref(),
            state.notice_input.read(cx).value().as_ref(),
            state.owner_input.read(cx).value().as_ref(),
            state.contact_input.read(cx).value().as_ref(),
            state.valid_until_input.read(cx).value().as_ref(),
            &taxonomy,
        );
        (taxonomy, label)
    }

    fn apply_classification_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(state_rc) = self.classification_dialog_state() else {
            return;
        };
        let (label, placement, show_on_cover, want_rename) = {
            let state = state_rc.borrow();
            let (_, maybe_label) = Self::build_preview_label(&state, cx);
            let Some(label) = maybe_label else {
                drop(state);
                self.show_alert(
                    text("shell.classification.title"),
                    text("shell.classification.error-empty"),
                    cx,
                );
                return;
            };
            (
                label,
                state.placement,
                state.show_on_cover,
                state.apply_filename_prefix,
            )
        };

        let opts = ApplyLabelOptions {
            label: label.clone(),
            placement,
            show_on_cover,
            header_template: None,
            footer_template: None,
        };

        // Fixed-layout PDF: export a stamped copy via Save As dialog on native desktop.
        #[cfg(not(target_family = "wasm"))]
        if let Some(pdf_bytes) = self.presentation().pdf_bytes.clone() {
            let base_name = self
                .current_file_name_str()
                .unwrap_or_else(|| "document.pdf".to_string());
            let suggested = label
                .suggested_filename(&base_name)
                .unwrap_or_else(|| base_name.clone());
            let dir = self
                .path
                .as_deref()
                .and_then(|p| p.parent())
                .map(|p| p.to_path_buf())
                .or_else(|| std::env::current_dir().ok())
                .unwrap_or_else(|| PathBuf::from("."));
            self.sensitivity_label = Some(label.clone());
            if label.requires_dlp_guard() {
                self.ai_dlp_override = false;
            }
            self.close_classification_dialog(window, cx);
            let prompt = cx.prompt_for_new_path(&dir, Some(&suggested));
            cx.spawn_in(window, async move |this, cx| {
                let Ok(Ok(Some(dest))) = prompt.await else {
                    return;
                };
                let dest_name = dest
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| suggested.clone());
                match ibis_formats::sensitivity::apply_classification_label(
                    &pdf_bytes,
                    Some(&dest_name),
                    &opts,
                ) {
                    Ok((out_bytes, _)) => {
                        if let Err(err) = std::fs::write(&dest, &out_bytes) {
                            let _ = this.update(cx, |this, cx| {
                                this.show_alert(
                                    text("shell.classification.title"),
                                    err.to_string().into(),
                                    cx,
                                );
                            });
                        } else {
                            let _ = this.update(cx, |this, cx| {
                                this.set_status(
                                    tformat(
                                        "shell.classification.pdf-saved",
                                        &[("name", &dest_name)],
                                    ),
                                    cx,
                                );
                            });
                        }
                    }
                    Err(err) => {
                        let _ = this.update(cx, |this, cx| {
                            this.show_alert(
                                text("shell.classification.title"),
                                err.into(),
                                cx,
                            );
                        });
                    }
                }
            })
            .detach();
            return;
        }

        #[cfg(target_family = "wasm")]
        if let Some(pdf_bytes) = self.presentation().pdf_bytes.clone() {
            let base_name = self
                .current_file_name_str()
                .unwrap_or_else(|| "document.pdf".to_string());
            let suggested = if want_rename {
                label
                    .suggested_filename(&base_name)
                    .unwrap_or_else(|| base_name.clone())
            } else {
                base_name
            };
            self.sensitivity_label = Some(label.clone());
            if label.requires_dlp_guard() {
                self.ai_dlp_override = false;
            }
            self.close_classification_dialog(window, cx);
            crate::web::local_fonts_start();
            cx.spawn_in(window, async move |this, cx| {
                crate::web::ensure_pdf_banner_cjk_font().await;
                let stamped = ibis_formats::sensitivity::apply_classification_label(
                    &pdf_bytes,
                    Some(&suggested),
                    &opts,
                );
                let _ = this.update_in(cx, |this, window, cx| match stamped {
                    Ok((out_bytes, _)) => {
                        let status_msg = tformat(
                            "shell.classification.pdf-saved",
                            &[("name", &suggested)],
                        );
                        let status_after = status_msg.clone();
                        let waiting = this.download_gated(
                            suggested,
                            "application/pdf".to_string(),
                            out_bytes,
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
                        this.show_alert(
                            text("shell.classification.title"),
                            err.into(),
                            cx,
                        );
                    }
                });
            })
            .detach();
            return;
        }

        // Editable DOCX / PPTX / XLSX / Markdown: apply directly in-memory and mark dirty.
        let _report =
            apply_classification_to_presentation(self.document.presentation_mut(), &opts);
        self.document.mark_dirty();
        let was_blocked = self
            .sensitivity_label
            .as_ref()
            .is_some_and(|l| l.requires_dlp_guard());
        if label.requires_dlp_guard() && !was_blocked {
            self.ai_dlp_override = false;
        }
        self.sensitivity_label = Some(label.clone());
        self.fix_selection();
        self.sync_peers(cx);
        self.close_classification_dialog(window, cx);

        #[cfg(not(target_family = "wasm"))]
        if want_rename
            && !self.is_host_bound()
            && let Some(old_path) = self.path.clone()
            && let Some(cur_name) = old_path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
            && let Some(suggested) = label.suggested_filename(&cur_name)
            && suggested != cur_name
        {
            let (stem, ext) = match suggested.rsplit_once('.') {
                Some((s, e)) if !s.is_empty() => (s.to_string(), format!(".{e}")),
                _ => (suggested.clone(), String::new()),
            };
            match crate::rename_file::rename_on_disk(&old_path, &stem, &ext) {
                Ok(Some(new_path)) => {
                    self.adopt_renamed_path(&old_path, &new_path, window, cx);
                    self.set_status(
                        tformat(
                            "shell.classification.applied-renamed",
                            &[("label", &label.format_badge_text()), ("name", &suggested)],
                        ),
                        cx,
                    );
                    return;
                }
                Ok(None) => {}
                Err(err) => {
                    self.show_alert(
                        text("shell.rename-file.error-title"),
                        err.message().into(),
                        cx,
                    );
                }
            }
        }
        #[cfg(target_family = "wasm")]
        if want_rename
            && !self.is_host_bound()
            && !crate::embed::is_view_only()
            && let Some(base_name) = self.current_file_name_str()
            && let Some(suggested) = label.suggested_filename(&base_name)
            && suggested != base_name
        {
            self.web.local_file_handle = wasm_bindgen::JsValue::UNDEFINED;
            self.file_name = Some(suggested.into());
            if self.manages_window_title() {
                self.refresh_window_title(window);
            }
        }

        self.set_status(
            tformat(
                "shell.classification.applied",
                &[("label", &label.format_badge_text())],
            ),
            cx,
        );
    }

    fn clear_classification_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.presentation().pdf_bytes.is_none() {
            if remove_classification_from_presentation(self.document.presentation_mut()) {
                self.document.mark_dirty();
            }
            self.fix_selection();
            self.sync_peers(cx);
        }
        self.sensitivity_label = None;
        self.ai_dlp_override = false;
        self.close_classification_dialog(window, cx);
        self.set_status(text("shell.classification.cleared").to_string(), cx);
    }

    pub(crate) fn classification_dialog(&self, cx: &mut Context<Self>) -> Option<chrome::SidebarPanel> {
        let state_rc = self.classification_dialog_state()?;
        let state = state_rc.borrow();

        let (taxonomy, preview_label) = Self::build_preview_label(&state, cx);
        let selected_profile = state.selected_profile.clone();
        let selected_tags = state.selected_tags.clone();
        let discovered_file = state.discovered_file.clone();
        let discovered_profile = state
            .discovered_taxonomy
            .as_ref()
            .map(|t| t.profile.clone());
        let placement = state.placement;
        let show_on_cover = state.show_on_cover;
        let apply_filename_prefix = state.apply_filename_prefix;

        let custom_tags_input = state.custom_tags_input.clone();
        let scope_input = state.scope_input.clone();
        let purpose_input = state.purpose_input.clone();
        let notice_input = state.notice_input.clone();
        let owner_input = state.owner_input.clone();
        let contact_input = state.contact_input.clone();
        let valid_until_input = state.valid_until_input.clone();
        drop(state);

        // 1. Profile tabs (workspace custom profile first when discovered)
        let mut profile_choices: Vec<(String, SharedString)> = Vec::new();
        if let Some(ref custom_prof) = discovered_profile {
            profile_choices.push((
                custom_prof.clone(),
                SharedString::from(tformat(
                    "shell.classification.profile-project",
                    &[("name", custom_prof)],
                )),
            ));
        }
        for (id, label_key) in [
            ("nco-gov", "shell.classification.profile-nco"),
            ("corporate", "shell.classification.profile-corporate"),
            ("tlp", "shell.classification.profile-tlp"),
        ] {
            if !profile_choices
                .iter()
                .any(|(existing, _)| existing.eq_ignore_ascii_case(id))
            {
                profile_choices.push((id.to_string(), text(label_key)));
            }
        }

        let mut profile_row = h_flex().gap_1().flex_wrap();
        for (idx, (prof_id, prof_label)) in profile_choices.into_iter().enumerate() {
            let active = selected_profile.eq_ignore_ascii_case(&prof_id);
            let prof_for_click = prof_id.clone();
            profile_row = profile_row.child(
                div()
                    .id(("class-prof", idx))
                    .px_2()
                    .py(px(3.))
                    .rounded(px(4.))
                    .border_1()
                    .text_xs()
                    .cursor_pointer()
                    .bg(if active { rgb(0x1a73e8) } else { rgb(0xf8f9fa) })
                    .border_color(if active { rgb(0x1a73e8) } else { rgb(0xdadce0) })
                    .text_color(if active { rgb(0xffffff) } else { rgb(0x3c4043) })
                    .font_weight(if active {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::NORMAL
                    })
                    .child(prof_label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(st) = this.classification_dialog_state() {
                            st.borrow_mut().selected_profile = prof_for_click.clone();
                            cx.notify();
                        }
                    })),
            );
        }

        // 2. Confidentiality tags (single select) + other tags (multi select)
        let conf_tags: Vec<TagDefinition> = taxonomy
            .tags
            .iter()
            .filter(|t| t.category == TagCategory::Confidentiality)
            .cloned()
            .collect();
        let other_tags: Vec<TagDefinition> = taxonomy
            .tags
            .iter()
            .filter(|t| t.category != TagCategory::Confidentiality)
            .cloned()
            .collect();

        let render_tag_chip = |prefix: &'static str,
                               idx: usize,
                               def: TagDefinition,
                               selected: bool,
                               cx: &mut Context<Self>| {
            let accent = def
                .badge_bg
                .as_deref()
                .and_then(ibis_formats::design_system::parse_hex_color)
                .map(|c| c.0)
                .unwrap_or(0x475569);
            let chip_label = if selected {
                format!("✓ {}", def.label)
            } else {
                def.label.clone()
            };
            div()
                .id((prefix, idx))
                .px_2()
                .py(px(3.))
                .rounded(px(12.))
                .border_1()
                .text_xs()
                .cursor_pointer()
                .bg(if selected { rgb(accent) } else { rgb(0xffffff) })
                .border_color(if selected { rgb(accent) } else { rgb(0xcbd5e1) })
                .text_color(if selected { rgb(0xffffff) } else { rgb(0x1e293b) })
                .font_weight(if selected {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::NORMAL
                })
                .child(chip_label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(st) = this.classification_dialog_state() {
                        let mut guard = st.borrow_mut();
                        let tax = active_taxonomy_for(
                            &guard.selected_profile,
                            guard.discovered_taxonomy.as_ref(),
                        );
                        toggle_tag_in_list(&mut guard.selected_tags, &def, &tax);
                        cx.notify();
                    }
                }))
        };

        let mut conf_chips = h_flex().gap_1().flex_wrap();
        for (i, def) in conf_tags.into_iter().enumerate() {
            let is_sel = selected_tags
                .iter()
                .any(|t| t.eq_ignore_ascii_case(&def.label));
            conf_chips = conf_chips.child(render_tag_chip("class-conf", i, def, is_sel, cx));
        }

        let mut other_chips = h_flex().gap_1().flex_wrap();
        for (i, def) in other_tags.into_iter().enumerate() {
            let is_sel = selected_tags
                .iter()
                .any(|t| t.eq_ignore_ascii_case(&def.label));
            other_chips = other_chips.child(render_tag_chip("class-other", i, def, is_sel, cx));
        }

        // 3. Visual placement chips
        let placements = [
            (LabelPlacement::Auto, "shell.classification.placement.auto"),
            (LabelPlacement::Badge, "shell.classification.placement.badge"),
            (LabelPlacement::Header, "shell.classification.placement.header"),
            (LabelPlacement::Footer, "shell.classification.placement.footer"),
            (
                LabelPlacement::HeaderAndFooter,
                "shell.classification.placement.both",
            ),
            (
                LabelPlacement::MetadataOnly,
                "shell.classification.placement.meta",
            ),
        ];
        let mut placement_row = h_flex().gap_1().flex_wrap();
        for (idx, (pl, key)) in placements.into_iter().enumerate() {
            let active = placement == pl;
            placement_row = placement_row.child(
                div()
                    .id(("class-place", idx))
                    .px_2()
                    .py(px(2.))
                    .rounded(px(4.))
                    .border_1()
                    .text_xs()
                    .cursor_pointer()
                    .bg(if active { rgb(0xe8f0fe) } else { rgb(0xffffff) })
                    .border_color(if active { rgb(0x1a73e8) } else { rgb(0xdadce0) })
                    .text_color(if active { rgb(0x1a73e8) } else { rgb(0x3c4043) })
                    .child(text(key))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(st) = this.classification_dialog_state() {
                            st.borrow_mut().placement = pl;
                            cx.notify();
                        }
                    })),
            );
        }

        // 4. Live preview & effective policy summary
        let current_name = self.current_file_name_str();
        let suggested_name = preview_label
            .as_ref()
            .and_then(|lbl| current_name.as_deref().and_then(|n| lbl.suggested_filename(n)))
            .filter(|sug| current_name.as_deref() != Some(sug.as_str()));

        let preview_box = if let Some(ref lbl) = preview_label {
            let colors = lbl.badge_colors();
            let policy = lbl
                .effective_policy
                .clone()
                .unwrap_or_else(|| lbl.evaluate_policy(&taxonomy));
            let mut policy_pills = h_flex().gap_1().flex_wrap();
            let pill = |label: SharedString, bg_hex: u32, fg_hex: u32| {
                div()
                    .px(px(6.))
                    .py(px(1.))
                    .rounded(px(3.))
                    .text_xs()
                    .bg(rgb(bg_hex))
                    .text_color(rgb(fg_hex))
                    .child(label)
            };
            if lbl.requires_dlp_guard() {
                policy_pills =
                    policy_pills.child(pill(text("shell.classification.policy.ai-block"), 0xfee2e2, 0x991b1b));
            }
            if policy.require_encryption {
                policy_pills =
                    policy_pills.child(pill(text("shell.classification.policy.encrypt"), 0xffedd5, 0x9a3412));
            }
            if policy.recommend_signature {
                policy_pills =
                    policy_pills.child(pill(text("shell.classification.policy.sign"), 0xe0e7ff, 0x3730a3));
            }
            if policy.strip_on_publish {
                policy_pills =
                    policy_pills.child(pill(text("shell.classification.policy.strip"), 0xdcfce7, 0x166534));
            }
            v_flex()
                .gap_1()
                .p_2()
                .rounded(px(6.))
                .border_1()
                .border_color(rgb(0xe2e8f0))
                .bg(rgb(0xf8fafc))
                .child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .flex_wrap()
                        .child(
                            div()
                                .px_2()
                                .py(px(2.))
                                .rounded(px(10.))
                                .bg(rgb(colors.bg.0))
                                .text_color(rgb(colors.text.0))
                                .text_xs()
                                .font_weight(FontWeight::BOLD)
                                .child(lbl.format_badge_text()),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(0x334155))
                                .child(lbl.format_banner_text()),
                        ),
                )
                .child(policy_pills)
        } else {
            v_flex()
                .p_2()
                .rounded(px(6.))
                .border_1()
                .border_color(rgb(0xe2e8f0))
                .bg(rgb(0xf8fafc))
                .child(
                    div()
                        .text_xs()
                        .text_color(chrome::text_secondary())
                        .child(text("shell.classification.preview-empty")),
                )
        };

        let is_pptx = self.kind() == ibis_formats::Kind::Presentation
            && self.presentation().pdf_bytes.is_none();
        let is_pdf = self.presentation().pdf_bytes.is_some();

        #[cfg(not(target_family = "wasm"))]
        let can_rename = !is_pdf && !self.is_host_bound() && self.path.is_some();
        #[cfg(target_family = "wasm")]
        let can_rename = !self.is_host_bound() && !crate::embed::is_view_only() && self.file_name.is_some();

        let mut body = chrome::panel_form()
            .w(px(500.))
            .gap_2()
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(text("shell.classification.profile")),
                    )
                    .child(profile_row)
                    .children(discovered_file.map(|p| {
                        div()
                            .text_xs()
                            .text_color(rgb(0x0f766e))
                            .child(tformat(
                                "shell.classification.workspace-dict",
                                &[("path", &p.display().to_string())],
                            ))
                    })),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(text("shell.classification.confidentiality")),
                    )
                    .child(conf_chips),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(text("shell.classification.other-tags")),
                    )
                    .child(other_chips),
            )
            .child(chrome::text_field_row(
                text("shell.classification.custom-tags"),
                chrome::transient_text_field(&custom_tags_input).full_width(),
            ))
            .child(chrome::text_field_row(
                text("shell.classification.scope"),
                chrome::transient_text_field(&scope_input).full_width(),
            ))
            .child(chrome::text_field_row(
                text("shell.classification.purpose"),
                chrome::transient_text_field(&purpose_input).full_width(),
            ))
            .child(chrome::text_field_row(
                text("shell.classification.notice"),
                chrome::transient_text_field(&notice_input).full_width(),
            ))
            .child(chrome::text_field_row(
                text("shell.classification.owner"),
                chrome::transient_text_field(&owner_input).full_width(),
            ))
            .child(chrome::text_field_row(
                text("shell.classification.contact"),
                chrome::transient_text_field(&contact_input).full_width(),
            ))
            .child(chrome::text_field_row(
                text("shell.classification.valid-until"),
                chrome::transient_text_field(&valid_until_input).full_width(),
            ))
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(text("shell.classification.placement")),
                    )
                    .child(placement_row),
            )
            .when(is_pptx, |d| {
                d.child(chrome::checkbox_row(
                    "",
                    [chrome::Checkbox::new("class-show-cover")
                        .label(text("shell.classification.show-on-cover"))
                        .checked(show_on_cover)
                        .on_click(cx.listener(|e, on: &bool, _, cx| {
                            if let Some(st) = e.classification_dialog_state() {
                                st.borrow_mut().show_on_cover = *on;
                                cx.notify();
                            }
                        }))],
                ))
            })
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(text("shell.classification.preview")),
                    )
                    .child(preview_box),
            );

        if can_rename && let Some(ref sug) = suggested_name {
            body = body.child(chrome::checkbox_row(
                "",
                [chrome::Checkbox::new("class-rename-prefix")
                    .label(SharedString::from(tformat(
                        "shell.classification.rename-prefix",
                        &[("name", sug)],
                    )))
                    .checked(apply_filename_prefix)
                    .on_click(cx.listener(|e, on: &bool, _, cx| {
                        if let Some(st) = e.classification_dialog_state() {
                            st.borrow_mut().apply_filename_prefix = *on;
                            cx.notify();
                        }
                    }))],
            ));
        }

        let apply_caption = if is_pdf {
            text("shell.classification.export-pdf")
        } else {
            text("shell.classification.apply")
        };

        let mut actions = chrome::action_bar().action(
            chrome::ActionDefinition::new(
                "classification-apply",
                apply_caption,
                chrome::ActionButtonKind::Primary,
            )
            .on_click(cx.listener(|e, _, w, cx| e.apply_classification_dialog(w, cx))),
        );
        if self.sensitivity_label.is_some() {
            actions = actions.action(
                chrome::ActionDefinition::new(
                    "classification-clear",
                    text("shell.classification.clear"),
                    chrome::ActionButtonKind::Normal,
                )
                .on_click(cx.listener(|e, _, w, cx| e.clear_classification_dialog(w, cx))),
            );
        }
        actions = actions.action(
            chrome::ActionDefinition::new(
                "classification-export-public",
                text("shell.classification.export-public"),
                chrome::ActionButtonKind::Normal,
            )
            .on_click(cx.listener(|e, _, w, cx| {
                e.close_classification_dialog(w, cx);
                e.export_public_copy(false, w, cx);
            })),
        );
        actions = actions.action(chrome::dialog_cancel_definition(cx));

        Some(chrome::SidebarPanel::with_footer(
            text("shell.classification.title"),
            body.into_any_element(),
            actions,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::{active_taxonomy_for, build_label_from_inputs, toggle_tag_in_list};
    use ibis_formats::classification_taxonomy::{ClassificationTaxonomy, profile_nco_gov};
    use ibis_formats::sensitivity::SensitivityLevel;

    #[test]
    fn toggling_confidentiality_replaces_previous_tier_while_restrictions_accumulate() {
        let tax = profile_nco_gov();
        let c2 = tax.find_tag("機密性2").unwrap();
        let c3 = tax.find_tag("機密性3").unwrap();
        let i2 = tax.find_tag("完全性2").unwrap();
        let no_copy = tax.find_tag("複製禁止").unwrap();

        let mut selected = Vec::new();
        toggle_tag_in_list(&mut selected, c2, &tax);
        toggle_tag_in_list(&mut selected, i2, &tax);
        toggle_tag_in_list(&mut selected, no_copy, &tax);
        assert_eq!(selected, vec!["機密性2", "完全性2", "複製禁止"]);

        // Switching confidentiality from 機密性2 -> 機密性3 replaces only the confidentiality tier.
        toggle_tag_in_list(&mut selected, c3, &tax);
        assert_eq!(selected, vec!["機密性3", "完全性2", "複製禁止"]);

        // Clicking 複製禁止 again toggles it off.
        toggle_tag_in_list(&mut selected, no_copy, &tax);
        assert_eq!(selected, vec!["機密性3", "完全性2"]);
    }

    #[test]
    fn builds_nco_and_custom_labels_from_dialog_inputs() {
        let custom_yaml = r##"
schema: sorane.classification.taxonomy.v1
profile: agency-x
extends:
  - nco-gov
tags:
  - id: agency.committee
    label: 特別委員会限り
    category: confidentiality
    sensitivity_level: restricted
    badge_bg: "#7F1D1D"
    filename_prefix: "【特委】"
    policy:
      block_external_ai: true
      require_encryption: true
      recommend_signature: true
"##;
        let discovered = ClassificationTaxonomy::from_yaml(custom_yaml).unwrap();
        let tax = active_taxonomy_for("agency-x", Some(&discovered));
        let lbl = build_label_from_inputs(
            "agency-x",
            &["特別委員会限り".to_string(), "完全性2".to_string()],
            "予算部会専用, 複製禁止",
            "特別委員会委員限り",
            "政策審議用",
            "会議後回収",
            "企画課",
            "内線 4321",
            "2027-03-31",
            &tax,
        )
        .expect("label");

        assert_eq!(lbl.level, SensitivityLevel::Restricted);
        assert_eq!(lbl.display_name, "特別委員会限り");
        assert_eq!(lbl.profile.as_deref(), Some("agency-x"));
        assert!(lbl.tags.contains(&"予算部会専用".to_string()));
        assert!(lbl.tags.contains(&"複製禁止".to_string()));
        assert_eq!(lbl.contact.as_deref(), Some("内線 4321"));
        assert_eq!(
            lbl.suggested_filename("議案書.docx").as_deref(),
            Some("【特委】議案書.docx")
        );
        assert!(lbl.requires_dlp_guard());
        let pol = lbl.effective_policy.as_ref().unwrap();
        assert!(pol.require_encryption);
        assert!(pol.recommend_signature);
    }
}
