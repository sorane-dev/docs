// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Desktop GUI workflows for:
//! 1. Public-release copy export (`app_export_public_copy` equivalent): strips Sorane
//!    classification metadata, visual badges/headers/footers/PDF banners, and personal/hidden
//!    metadata, suggests a prefix-free public filename, and enforces the confidential guard.
//! 2. Controlled distribution package wizard (`app_export_distribution_package` equivalent):
//!    builds per-recipient sanitized, watermarked, individually encrypted (public-key `age` or
//!    CSPRNG password), policy-enforced, optionally Ed25519 detached-signed copies along with
//!    a password-free `distribution-manifest.json` and separate out-of-band `soraneSend`
//!    key-handoff envelopes (`sorane.docs.key_handoff.v1` + 6-digit SAS).

use std::cell::RefCell;
#[cfg(not(target_family = "wasm"))]
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui_kit::component::input::InputState;
use gpui_kit::component::{Sizable as _, h_flex, v_flex};
use gpui_kit::*;
use ibis_formats::classification_taxonomy::{ClassificationTaxonomy, strip_filename_prefix};
use ibis_formats::distribution::{
    DistributionBatch, DistributionOptions, DistributionSignatureFormat,
    DistributionSigningConfig, RecipientSpec, prepare_distribution_packages,
};
use ibis_formats::key_handoff::{
    DeliveryMode, KeyHandoffEnvelope, KeyHandoffRecipient, KeyHandoffRequest,
    build_key_handoff_envelope, to_soranesend_submission,
};
use ibis_formats::sensitivity::{
    RemoveLabelOptions, RemoveLabelReport, remove_classification_label,
};

use super::chrome;
use super::editor::BaseEditor;
use super::i18n::{format as tformat, text};
use super::palette::rgb;

const MEMORY_KEY: &str = "distribution.dialog";

pub(crate) struct DistributionDialogState {
    recipients_input: Entity<InputState>,
    watermark_prefix_input: Entity<InputState>,
    purpose_input: Entity<InputState>,
    notice_input: Entity<InputState>,
    sanitize: bool,
    watermark: bool,
    encrypt: bool,
    enforce_policy: bool,
    sign_when_recommended: bool,
    sign_always: bool,
    signature_format: DistributionSignatureFormat,
    write_key_handoff: bool,
    sidebar: bool,
}

type Shared = Rc<RefCell<DistributionDialogState>>;

/// Parse semicolon- or newline-separated recipient entries.
/// Each entry has comma-separated fields:
/// `DisplayName[, email_or_did[, age1_or_ssh_ed25519_pubkey]]`.
pub(crate) fn parse_recipients_spec(raw: &str) -> Result<Vec<RecipientSpec>, String> {
    let mut out = Vec::new();
    for entry in raw.split(['\n', '\r', ';', '；']) {
        let trimmed = entry.trim();
        if trimmed.is_empty() {
            continue;
        }
        let parts: Vec<&str> = trimmed
            .split([',', '、'])
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        let Some(&display_name) = parts.first() else {
            continue;
        };
        let mut recipient_did: Option<String> = None;
        let mut alias: Option<String> = None;
        let mut public_keys: Vec<String> = Vec::new();
        for &field in parts.iter().skip(1) {
            if field.starts_with("did:") {
                recipient_did = Some(field.to_string());
            } else if field.starts_with("age1") || field.starts_with("ssh-ed25519 ") {
                public_keys.push(field.to_string());
            } else if field.contains('@') && alias.is_none() {
                alias = Some(field.to_string());
            } else if alias.is_none() {
                alias = Some(field.to_string());
            }
        }
        let idx = out.len() + 1;
        let token: String = display_name
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .take(20)
            .collect();
        let id = if token.is_empty() {
            format!("recipient_{idx}")
        } else {
            format!("r{idx}_{}", token.to_ascii_lowercase())
        };
        out.push(RecipientSpec {
            id,
            display_name: display_name.to_string(),
            recipient_did,
            alias,
            public_keys,
            distribution_scope: Some(display_name.to_string()),
        });
    }
    if out.is_empty() {
        return Err("at least one recipient is required".to_string());
    }
    Ok(out)
}

/// Build a sanitized public-release copy of `source_bytes` and suggest a prefix-free
/// filename (e.g. `【機１】議事録.docx` -> `議事録.docx`).
pub(crate) fn build_public_copy_bytes(
    source_bytes: &[u8],
    source_filename: &str,
    taxonomy: Option<ClassificationTaxonomy>,
    allow_confidential: bool,
) -> Result<(Vec<u8>, RemoveLabelReport, String), String> {
    let fallback_tax = taxonomy
        .clone()
        .unwrap_or_else(ClassificationTaxonomy::builtin_default);
    let mut opts = RemoveLabelOptions::default();
    opts.sanitize = true;
    opts.allow_confidential = allow_confidential;
    opts.taxonomy = taxonomy;

    let (clean_bytes, report) =
        remove_classification_label(source_bytes, Some(source_filename), &opts)?;
    let suggested = report
        .suggested_public_filename
        .clone()
        .unwrap_or_else(|| strip_filename_prefix(source_filename, &fallback_tax));
    Ok((clean_bytes, report, suggested))
}

pub(crate) struct DistributionPackageRequest<'a> {
    pub source_bytes: &'a [u8],
    pub source_filename: &'a str,
    pub recipients: &'a [RecipientSpec],
    pub opts: DistributionOptions,
    pub write_key_handoff: bool,
    pub created_unix: u64,
}

pub(crate) struct RecipientHandoffFile {
    pub filename: String,
    pub envelope: KeyHandoffEnvelope,
    pub soranesend_submission: Option<serde_json::Value>,
}

pub(crate) struct DistributionPackageOutput {
    pub batch: DistributionBatch,
    pub handoffs: Vec<RecipientHandoffFile>,
}

/// Run the full controlled-distribution pipeline (sanitize -> tag/label -> watermark ->
/// encrypt -> optional detached signing -> separate `soraneSend` key-handoff envelopes).
pub(crate) fn execute_distribution_package_pipeline(
    req: &DistributionPackageRequest<'_>,
    random: &mut dyn FnMut(&mut [u8]),
) -> Result<DistributionPackageOutput, String> {
    let batch = prepare_distribution_packages(
        req.source_bytes,
        req.source_filename,
        req.recipients,
        &req.opts,
        random,
    )?;

    let mut handoffs = Vec::new();
    if req.write_key_handoff {
        for (art, spec) in batch.artifacts.iter().zip(req.recipients.iter()) {
            let delivery_mode = if art.password.is_some() {
                DeliveryMode::OutOfBandPassword
            } else {
                DeliveryMode::DirectE2eeDocument
            };
            let env = build_key_handoff_envelope(
                &KeyHandoffRequest {
                    filename: &art.manifest_entry.filename,
                    format: Some(&batch.manifest.format),
                    document_bytes: &art.bytes,
                    distribution_id: Some(&art.manifest_entry.distribution_id),
                    encryption: art.manifest_entry.encryption.as_deref(),
                    sensitivity_label: batch.manifest.sensitivity_label.clone(),
                    delivery_mode,
                    sender_did: None,
                    recipient: KeyHandoffRecipient {
                        display_name: spec.display_name.clone(),
                        did: spec.recipient_did.clone(),
                        alias: spec.alias.clone(),
                        corporate_number: None,
                    },
                    password: art.password.as_deref(),
                    expires_in_seconds: None,
                    require_receipt_vc: true,
                    note: req.opts.distribution_purpose.as_deref(),
                },
                req.created_unix,
                random,
            )?;
            let soranesend_submission = if env.recipient.did.is_some() {
                to_soranesend_submission(&env, None).ok()
            } else {
                None
            };
            handoffs.push(RecipientHandoffFile {
                filename: format!("handoff-{}.json", spec.id),
                envelope: env,
                soranesend_submission,
            });
        }
    }

    Ok(DistributionPackageOutput { batch, handoffs })
}

fn safe_distribution_stem(source_filename: &str) -> String {
    let stem = source_filename
        .rsplit_once('.')
        .map(|(s, _)| s)
        .unwrap_or(source_filename);
    let safe: String = stem
        .chars()
        .map(|c| {
            if c == '/' || c == '\\' || c == ':' || c == '*' || c == '?' || c == '"' || c == '<' || c == '>' || c == '|' {
                '_'
            } else {
                c
            }
        })
        .collect();
    if safe.is_empty() { "document".to_string() } else { safe }
}

fn distribution_entries(output: &DistributionPackageOutput) -> Result<Vec<(String, Vec<u8>)>, String> {
    let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
    for art in &output.batch.artifacts {
        entries.push((art.manifest_entry.filename.clone(), art.bytes.clone()));
        if let (Some(sig_name), Some(sig_bytes)) =
            (&art.manifest_entry.signature_filename, &art.signature_bytes)
        {
            entries.push((sig_name.clone(), sig_bytes.clone()));
        }
    }

    if let Some(ref pub_key) = output.batch.manifest.signing_public_key {
        let key_name = if pub_key.contains("-----BEGIN PGP PUBLIC KEY BLOCK-----") {
            "distribution-signing-key.asc"
        } else {
            "distribution-signing-key.pub"
        };
        entries.push((key_name.to_string(), pub_key.as_bytes().to_vec()));
    }

    let manifest_bytes =
        serde_json::to_vec_pretty(&output.batch.manifest).map_err(|e| e.to_string())?;
    entries.push(("distribution-manifest.json".to_string(), manifest_bytes));

    for h in &output.handoffs {
        let payload = serde_json::json!({
            "envelope": h.envelope,
            "soranesend_submission": h.soranesend_submission,
        });
        let bytes = serde_json::to_vec_pretty(&payload).map_err(|e| e.to_string())?;
        entries.push((format!("out-of-band-handoff/{}", h.filename), bytes));
    }
    Ok(entries)
}

/// Write a generated distribution batch into `<base_dir>/distribution-<stem>/`, keeping
/// the password-free `distribution-manifest.json` strictly separate from
/// `out-of-band-handoff/handoff-*.json`.
#[cfg(not(target_family = "wasm"))]
pub(crate) fn write_distribution_package_to_dir(
    base_dir: &Path,
    source_filename: &str,
    output: &DistributionPackageOutput,
) -> Result<PathBuf, String> {
    let safe_stem = safe_distribution_stem(source_filename);
    let out_dir = base_dir.join(format!("distribution-{safe_stem}"));
    std::fs::create_dir_all(&out_dir).map_err(|e| e.to_string())?;

    for (rel_path, bytes) in distribution_entries(output)? {
        let target = out_dir.join(&rel_path);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        std::fs::write(&target, &bytes).map_err(|e| e.to_string())?;
    }

    Ok(out_dir)
}

/// Pack a generated distribution batch into a single ZIP archive (`distribution-<stem>.zip`)
/// for browser download, preserving the `out-of-band-handoff/` directory separation.
#[cfg_attr(not(target_family = "wasm"), allow(dead_code))]
pub(crate) fn build_distribution_package_zip(
    source_filename: &str,
    output: &DistributionPackageOutput,
) -> Result<(String, Vec<u8>), String> {
    let safe_stem = safe_distribution_stem(source_filename);
    let root_folder = format!("distribution-{safe_stem}");
    let mut writer = ibis_ooxml::zip::Writer::new();
    for (rel_path, bytes) in distribution_entries(output)? {
        let entry_name = format!("{root_folder}/{rel_path}");
        writer
            .add(&entry_name, ibis_ooxml::zip::EntryMeta::new(), &bytes)
            .map_err(|e| e.to_string())?;
    }
    let zip_bytes = writer.finish().map_err(|e| e.to_string())?;
    Ok((format!("{root_folder}.zip"), zip_bytes))
}

fn unix_seconds_to_ymd(unix_secs: u64) -> (i32, u8, u8) {
    // Howard Hinnant's civil-from-days algorithm (UTC).
    let z = (unix_secs / 86_400) as i64 + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + if m <= 2 { 1 } else { 0 };
    (year as i32, m as u8, d as u8)
}

fn fill_csprng(buf: &mut [u8]) {
    getrandom::fill(buf).expect("CSPRNG unavailable");
}

impl BaseEditor {
    /// Extract the active document's raw bytes (Markdown source, PDF bytes for fixed-layout PDFs,
    /// otherwise `current_bytes()`) and current filename.
    pub(crate) fn active_security_source_bytes(&self) -> Result<(Vec<u8>, String), String> {
        let name = self
            .current_file_name_str()
            .unwrap_or_else(|| "document.docx".to_string());
        if self.is_markdown_path()
            && let Ok((_, md)) = self.live_read_markdown_source()
        {
            return Ok((md.into_bytes(), name));
        }
        if let Some(pdf) = self.presentation().pdf_bytes.as_deref() {
            return Ok((pdf.to_vec(), name));
        }
        let bytes = self.current_bytes()?;
        Ok((bytes, name))
    }

    /// Export a clean public-release copy (`strip_on_publish`): removes Sorane-managed
    /// classification metadata & visual badges/headers/footers/PDF banners, sanitizes
    /// personal/hidden metadata, and suggests a prefix-stripped filename.
    ///
    /// Refuses `Confidential`/`Restricted` documents unless `allow_confidential` is `true`.
    pub fn export_public_copy(
        &mut self,
        allow_confidential: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.has_document {
            return;
        }
        let (source_bytes, source_name) = match self.active_security_source_bytes() {
            Ok(pair) => pair,
            Err(err) => {
                self.show_alert(text("shell.public-copy.title"), err.into(), cx);
                return;
            }
        };
        #[cfg(not(target_family = "wasm"))]
        let taxonomy = ClassificationTaxonomy::discover_for_dir(
            self.path.as_deref().and_then(|p| p.parent()),
        )
        .map(|(_, t)| t);
        #[cfg(target_family = "wasm")]
        let taxonomy: Option<ClassificationTaxonomy> = None;

        let (clean_bytes, _report, suggested) =
            match build_public_copy_bytes(&source_bytes, &source_name, taxonomy, allow_confidential)
            {
                Ok(out) => out,
                Err(err) => {
                    self.show_alert(text("shell.public-copy.title"), err.into(), cx);
                    return;
                }
            };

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
                    .unwrap_or_else(|| suggested.clone());
                match std::fs::write(&dest, &clean_bytes) {
                    Ok(()) => {
                        let _ = this.update(cx, |this, cx| {
                            this.set_status(
                                tformat("shell.public-copy.saved", &[("name", &dest_name)]),
                                cx,
                            );
                        });
                    }
                    Err(err) => {
                        let _ = this.update(cx, |this, cx| {
                            this.show_alert(
                                text("shell.public-copy.title"),
                                err.to_string().into(),
                                cx,
                            );
                        });
                    }
                }
            })
            .detach();
        }
        #[cfg(target_family = "wasm")]
        {
            let mime = crate::web::mime_for_file_name(&suggested);
            if !self.browser_export(suggested.clone(), mime, clean_bytes, window, cx) {
                self.set_status(
                    tformat("shell.public-copy.saved", &[("name", &suggested)]),
                    cx,
                );
            }
        }
    }

    pub(crate) fn distribution_dialog_is_open(&self) -> bool {
        self.distribution_dialog_state().is_some()
    }

    fn distribution_dialog_state(&self) -> Option<Shared> {
        self.document_memory
            .get::<Option<Shared>>(MEMORY_KEY)
            .flatten()
    }

    /// Open the controlled distribution package wizard modal dialog.
    pub fn open_distribution_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.has_document || self.distribution_dialog_state().is_some() {
            return;
        }
        self.end_text_edit(window, cx);
        if self.dialog.active {
            self.close_dialog(window, cx);
        }

        let existing = self.sensitivity_label.clone();
        let default_wm = existing
            .as_ref()
            .map(|l| l.format_badge_text())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "CONFIDENTIAL".to_string());
        let default_purpose = existing
            .as_ref()
            .and_then(|l| l.distribution_purpose.clone())
            .unwrap_or_default();
        let default_notice = existing
            .as_ref()
            .and_then(|l| l.handling_notice.clone())
            .unwrap_or_default();

        let recipients_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(text("shell.distribution.recipients-placeholder"))
        });
        let watermark_prefix_input = cx.new(|cx| {
            InputState::new(window, cx).default_value(default_wm)
        });
        let purpose_input = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(default_purpose)
                .placeholder(text("shell.distribution.purpose-placeholder"))
        });
        let notice_input = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(default_notice)
                .placeholder(text("shell.distribution.notice-placeholder"))
        });

        let sidebar = self.sidebar_open;
        let state = Rc::new(RefCell::new(DistributionDialogState {
            recipients_input,
            watermark_prefix_input,
            purpose_input,
            notice_input,
            sanitize: true,
            watermark: true,
            encrypt: true,
            enforce_policy: true,
            sign_when_recommended: true,
            sign_always: false,
            signature_format: DistributionSignatureFormat::Sshsig,
            write_key_handoff: true,
            sidebar,
        }));
        self.document_memory.set(MEMORY_KEY, Some(state));
        self.sidebar_open = true;
        self.dialog = Default::default();
        cx.notify();
    }

    pub(crate) fn close_distribution_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(state) = self.distribution_dialog_state() {
            self.sidebar_open = state.borrow().sidebar;
        }
        self.distribution_dialog_discard();
        self.dialog = Default::default();
        self.focus_handle.focus(window, cx);
        cx.notify();
    }

    pub(crate) fn distribution_dialog_discard(&mut self) {
        self.document_memory.set(MEMORY_KEY, None::<Shared>);
    }

    fn export_distribution_package(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(state_rc) = self.distribution_dialog_state() else {
            return;
        };
        let (
            raw_recipients,
            wm_prefix,
            purpose,
            notice,
            sanitize,
            watermark,
            encrypt,
            enforce_policy,
            sign_when_recommended,
            sign_always,
            sig_format,
            write_key_handoff,
        ) = {
            let st = state_rc.borrow();
            (
                st.recipients_input.read(cx).value().to_string(),
                st.watermark_prefix_input.read(cx).value().to_string(),
                st.purpose_input.read(cx).value().to_string(),
                st.notice_input.read(cx).value().to_string(),
                st.sanitize,
                st.watermark,
                st.encrypt,
                st.enforce_policy,
                st.sign_when_recommended,
                st.sign_always,
                st.signature_format,
                st.write_key_handoff,
            )
        };

        let recipients = match parse_recipients_spec(&raw_recipients) {
            Ok(list) => list,
            Err(_) => {
                self.show_alert(
                    text("shell.distribution.title"),
                    text("shell.distribution.error-recipients"),
                    cx,
                );
                return;
            }
        };

        let (source_bytes, source_name) = match self.active_security_source_bytes() {
            Ok(pair) => pair,
            Err(err) => {
                self.show_alert(text("shell.distribution.title"), err.into(), cx);
                return;
            }
        };

        #[cfg(not(target_family = "wasm"))]
        let taxonomy = ClassificationTaxonomy::discover_for_dir(
            self.path.as_deref().and_then(|p| p.parent()),
        )
        .map(|(_, t)| t);
        #[cfg(target_family = "wasm")]
        let taxonomy: Option<ClassificationTaxonomy> = None;

        let now_unix = crate::clock::unix_millis() / 1_000;
        let (year, month, day) = unix_seconds_to_ymd(now_unix);
        let date_label = format!("{year:04}-{month:02}-{day:02}");

        let mut opts = DistributionOptions::default();
        opts.sanitize = sanitize;
        opts.watermark = watermark;
        if !wm_prefix.trim().is_empty() {
            opts.watermark_prefix = wm_prefix.trim().to_string();
        }
        opts.encrypt = encrypt;
        opts.enforce_policy = enforce_policy;
        opts.timestamp_label = date_label;
        opts.taxonomy = taxonomy;
        if let Some(ref lbl) = self.sensitivity_label {
            opts.classification_profile = lbl.profile.clone();
            opts.classification_tags = lbl.effective_tag_inputs();
            opts.sensitivity = Some(lbl.display_name.clone());
            opts.embed_classification_label = true;
        }
        if !purpose.trim().is_empty() {
            opts.distribution_purpose = Some(purpose.trim().to_string());
            opts.embed_classification_label = true;
        }
        if !notice.trim().is_empty() {
            opts.handling_notice = Some(notice.trim().to_string());
            opts.embed_classification_label = true;
        }
        if sign_always || sign_when_recommended {
            let mut seed = [0u8; 32];
            fill_csprng(&mut seed);
            opts.signing = Some(DistributionSigningConfig {
                format: sig_format,
                seed,
                signer_label: "soraneDocs Distribution".to_string(),
                namespace: "file".to_string(),
                created_unix: now_unix.min(u32::MAX as u64) as u32,
                only_when_recommended: !sign_always && sign_when_recommended,
            });
        }

        self.close_distribution_dialog(window, cx);
        #[cfg(not(target_family = "wasm"))]
        {
            let picked = cx.prompt_for_paths(PathPromptOptions {
                files: false,
                directories: true,
                extensions: Vec::new(),
                multiple: false,
                prompt: Some(text("shell.distribution.choose-dir")),
            });

            cx.spawn_in(window, async move |this, cx| {
                let Ok(Ok(Some(paths))) = picked.await else {
                    return;
                };
                let Some(base_dir) = paths.into_iter().next() else {
                    return;
                };
                let req = DistributionPackageRequest {
                    source_bytes: &source_bytes,
                    source_filename: &source_name,
                    recipients: &recipients,
                    opts,
                    write_key_handoff,
                    created_unix: now_unix,
                };
                let mut rng = fill_csprng;
                match execute_distribution_package_pipeline(&req, &mut rng)
                    .and_then(|out| {
                        let count = out.batch.artifacts.len();
                        let signed = out
                            .batch
                            .artifacts
                            .iter()
                            .filter(|a| a.signature_bytes.is_some())
                            .count();
                        let out_dir = write_distribution_package_to_dir(&base_dir, &source_name, &out)?;
                        Ok((out_dir, count, signed))
                    })
                {
                    Ok((out_dir, count, signed)) => {
                        let dir_name = out_dir
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_else(|| out_dir.display().to_string());
                        let _ = this.update(cx, |this, cx| {
                            this.set_status(
                                tformat(
                                    "shell.distribution.saved",
                                    &[
                                        ("dir", &dir_name),
                                        ("count", &count.to_string()),
                                        ("signed", &signed.to_string()),
                                    ],
                                ),
                                cx,
                            );
                        });
                    }
                    Err(err) => {
                        let _ = this.update(cx, |this, cx| {
                            this.show_alert(text("shell.distribution.title"), err.into(), cx);
                        });
                    }
                }
            })
            .detach();
        }
        #[cfg(target_family = "wasm")]
        {
            let req = DistributionPackageRequest {
                source_bytes: &source_bytes,
                source_filename: &source_name,
                recipients: &recipients,
                opts,
                write_key_handoff,
                created_unix: now_unix,
            };
            let mut rng = fill_csprng;
            match execute_distribution_package_pipeline(&req, &mut rng).and_then(|out| {
                let count = out.batch.artifacts.len();
                let signed = out
                    .batch
                    .artifacts
                    .iter()
                    .filter(|a| a.signature_bytes.is_some())
                    .count();
                let (zip_name, zip_bytes) = build_distribution_package_zip(&source_name, &out)?;
                Ok((zip_name, zip_bytes, count, signed))
            }) {
                Ok((zip_name, zip_bytes, count, signed)) => {
                    if !self.browser_export(
                        zip_name.clone(),
                        "application/zip",
                        zip_bytes,
                        window,
                        cx,
                    ) {
                        self.set_status(
                            tformat(
                                "shell.distribution.saved",
                                &[
                                    ("dir", &zip_name),
                                    ("count", &count.to_string()),
                                    ("signed", &signed.to_string()),
                                ],
                            ),
                            cx,
                        );
                    }
                }
                Err(err) => {
                    self.show_alert(text("shell.distribution.title"), err.into(), cx);
                }
            }
        }
    }

    pub(crate) fn distribution_dialog(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<chrome::SidebarPanel> {
        let state_rc = self.distribution_dialog_state()?;
        let state = state_rc.borrow();

        let recipients_input = state.recipients_input.clone();
        let watermark_prefix_input = state.watermark_prefix_input.clone();
        let purpose_input = state.purpose_input.clone();
        let notice_input = state.notice_input.clone();
        let sanitize = state.sanitize;
        let watermark = state.watermark;
        let encrypt = state.encrypt;
        let enforce_policy = state.enforce_policy;
        let sign_when_recommended = state.sign_when_recommended;
        let sign_always = state.sign_always;
        let sig_format = state.signature_format;
        let write_key_handoff = state.write_key_handoff;
        drop(state);

        let raw_recip = recipients_input.read(cx).value().to_string();
        let parsed_recips = parse_recipients_spec(&raw_recip).unwrap_or_default();

        let mut recip_chips = h_flex().gap_1().flex_wrap();
        if parsed_recips.is_empty() {
            recip_chips = recip_chips.child(
                div()
                    .text_xs()
                    .text_color(rgb(0x6b7280))
                    .child(text("shell.distribution.recipients-hint")),
            );
        } else {
            for r in &parsed_recips {
                let badge = if !r.public_keys.is_empty() {
                    format!("{} [age/SSH]", r.display_name)
                } else if r.recipient_did.is_some() {
                    format!("{} [DID]", r.display_name)
                } else {
                    r.display_name.clone()
                };
                recip_chips = recip_chips.child(
                    div()
                        .px(px(6.))
                        .py(px(2.))
                        .rounded(px(4.))
                        .bg(rgb(0xe8f0fe))
                        .text_color(rgb(0x1a73e8))
                        .text_xs()
                        .child(SharedString::from(badge)),
                );
            }
        }

        let sig_row = h_flex()
            .gap_1()
            .items_center()
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(0x4b5563))
                    .child(text("shell.distribution.sig-format")),
            )
            .child(
                div()
                    .id("dist-sig-sshsig")
                    .px_2()
                    .py(px(2.))
                    .rounded(px(4.))
                    .border_1()
                    .text_xs()
                    .cursor_pointer()
                    .bg(if sig_format == DistributionSignatureFormat::Sshsig {
                        rgb(0x111827)
                    } else {
                        rgb(0xf8f9fa)
                    })
                    .border_color(rgb(0xdadce0))
                    .text_color(if sig_format == DistributionSignatureFormat::Sshsig {
                        rgb(0xffffff)
                    } else {
                        rgb(0x3c4043)
                    })
                    .child("SSHSIG (.sig)")
                    .on_click(cx.listener(|e, _, _, cx| {
                        if let Some(st) = e.distribution_dialog_state() {
                            st.borrow_mut().signature_format = DistributionSignatureFormat::Sshsig;
                            cx.notify();
                        }
                    })),
            )
            .child(
                div()
                    .id("dist-sig-openpgp")
                    .px_2()
                    .py(px(2.))
                    .rounded(px(4.))
                    .border_1()
                    .text_xs()
                    .cursor_pointer()
                    .bg(if sig_format == DistributionSignatureFormat::OpenPgpDetached {
                        rgb(0x111827)
                    } else {
                        rgb(0xf8f9fa)
                    })
                    .border_color(rgb(0xdadce0))
                    .text_color(if sig_format == DistributionSignatureFormat::OpenPgpDetached {
                        rgb(0xffffff)
                    } else {
                        rgb(0x3c4043)
                    })
                    .child("OpenPGP (.asc)")
                    .on_click(cx.listener(|e, _, _, cx| {
                        if let Some(st) = e.distribution_dialog_state() {
                            st.borrow_mut().signature_format =
                                DistributionSignatureFormat::OpenPgpDetached;
                            cx.notify();
                        }
                    })),
            )
            .child(
                div()
                    .id("dist-sig-openpgp-keys")
                    .px_2()
                    .py(px(2.))
                    .rounded(px(4.))
                    .border_1()
                    .border_color(rgb(0xdadce0))
                    .bg(rgb(0xffffff))
                    .text_xs()
                    .text_color(rgb(0x1a73e8))
                    .cursor_pointer()
                    .child(
                        if crate::i18n::language() == ibis_office_base::i18n::Language::Japanese {
                            "公開鍵ストア…"
                        } else {
                            "Manage Keys…"
                        },
                    )
                    .on_click(cx.listener(|e, _, w, cx| {
                        e.open_openpgp_keys_dialog(w, cx);
                    })),
            );

        let body = v_flex()
            .gap_3()
            .w(px(520.))
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(0x4b5563))
                    .child(text("shell.distribution.intro")),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(text("shell.distribution.recipients")),
                    )
                    .child(gpui_kit::component::input::Input::new(&recipients_input).small())
                    .child(recip_chips),
            )
            .child(chrome::text_field_row(
                text("shell.distribution.watermark-prefix"),
                chrome::transient_text_field(&watermark_prefix_input).full_width(),
            ))
            .child(chrome::text_field_row(
                text("shell.distribution.purpose"),
                chrome::transient_text_field(&purpose_input).full_width(),
            ))
            .child(chrome::text_field_row(
                text("shell.distribution.notice"),
                chrome::transient_text_field(&notice_input).full_width(),
            ))
            .child(
                v_flex()
                    .gap_1()
                    .child(chrome::checkbox_row(
                        "",
                        [chrome::Checkbox::new("dist-opt-sanitize")
                            .label(text("shell.distribution.opt-sanitize"))
                            .checked(sanitize)
                            .on_click(cx.listener(|e, on: &bool, _, cx| {
                                if let Some(st) = e.distribution_dialog_state() {
                                    st.borrow_mut().sanitize = *on;
                                    cx.notify();
                                }
                            }))],
                    ))
                    .child(chrome::checkbox_row(
                        "",
                        [chrome::Checkbox::new("dist-opt-watermark")
                            .label(text("shell.distribution.opt-watermark"))
                            .checked(watermark)
                            .on_click(cx.listener(|e, on: &bool, _, cx| {
                                if let Some(st) = e.distribution_dialog_state() {
                                    st.borrow_mut().watermark = *on;
                                    cx.notify();
                                }
                            }))],
                    ))
                    .child(chrome::checkbox_row(
                        "",
                        [chrome::Checkbox::new("dist-opt-encrypt")
                            .label(text("shell.distribution.opt-encrypt"))
                            .checked(encrypt)
                            .on_click(cx.listener(|e, on: &bool, _, cx| {
                                if let Some(st) = e.distribution_dialog_state() {
                                    st.borrow_mut().encrypt = *on;
                                    cx.notify();
                                }
                            }))],
                    ))
                    .child(chrome::checkbox_row(
                        "",
                        [chrome::Checkbox::new("dist-opt-enforce")
                            .label(text("shell.distribution.opt-enforce"))
                            .checked(enforce_policy)
                            .on_click(cx.listener(|e, on: &bool, _, cx| {
                                if let Some(st) = e.distribution_dialog_state() {
                                    st.borrow_mut().enforce_policy = *on;
                                    cx.notify();
                                }
                            }))],
                    ))
                    .child(chrome::checkbox_row(
                        "",
                        [chrome::Checkbox::new("dist-opt-sign-rec")
                            .label(text("shell.distribution.opt-sign-rec"))
                            .checked(sign_when_recommended)
                            .on_click(cx.listener(|e, on: &bool, _, cx| {
                                if let Some(st) = e.distribution_dialog_state() {
                                    st.borrow_mut().sign_when_recommended = *on;
                                    cx.notify();
                                }
                            }))],
                    ))
                    .child(chrome::checkbox_row(
                        "",
                        [chrome::Checkbox::new("dist-opt-sign-always")
                            .label(text("shell.distribution.opt-sign-always"))
                            .checked(sign_always)
                            .on_click(cx.listener(|e, on: &bool, _, cx| {
                                if let Some(st) = e.distribution_dialog_state() {
                                    st.borrow_mut().sign_always = *on;
                                    cx.notify();
                                }
                            }))],
                    ))
                    .child(sig_row)
                    .child(chrome::checkbox_row(
                        "",
                        [chrome::Checkbox::new("dist-opt-handoff")
                            .label(text("shell.distribution.opt-handoff"))
                            .checked(write_key_handoff)
                            .on_click(cx.listener(|e, on: &bool, _, cx| {
                                if let Some(st) = e.distribution_dialog_state() {
                                    st.borrow_mut().write_key_handoff = *on;
                                    cx.notify();
                                }
                            }))],
                    )),
            );

        let actions = chrome::action_bar()
            .action(
                chrome::ActionDefinition::new(
                    "distribution-export",
                    text("shell.distribution.export"),
                    chrome::ActionButtonKind::Primary,
                )
                .on_click(cx.listener(|e, _, w, cx| e.export_distribution_package(w, cx))),
            )
            .action(chrome::dialog_cancel_definition(cx));

        Some(chrome::SidebarPanel::with_footer(
            text("shell.distribution.title"),
            body.into_any_element(),
            actions,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::{
        DistributionPackageRequest, build_distribution_package_zip, build_public_copy_bytes,
        execute_distribution_package_pipeline, parse_recipients_spec, unix_seconds_to_ymd,
    };
    use ibis_formats::distribution::{
        DistributionOptions, DistributionSignatureFormat, DistributionSigningConfig,
    };

    #[test]
    fn unix_seconds_to_ymd_handles_epoch_leap_year_and_modern_dates() {
        assert_eq!(unix_seconds_to_ymd(0), (1970, 1, 1));
        assert_eq!(unix_seconds_to_ymd(1_709_164_800), (2024, 2, 29));
        assert_eq!(unix_seconds_to_ymd(1_709_251_200), (2024, 3, 1));
        assert_eq!(unix_seconds_to_ymd(1_765_065_600), (2025, 12, 7));
    }

    #[test]
    fn parses_multi_recipient_specs_with_dids_emails_and_public_keys() {
        let raw = "株式会社A, alice@example.com; 株式会社B, did:key:z6MkpTHR8VNsBxYAAWHut2Geadd9jSwuBV8xRoAnwWsdvktH, age1ql3z7hjy54pw3hyww5ayyfg7zqgvc7w3j2elw8zmrj2kg5sfn9aqmcac8p";
        let list = parse_recipients_spec(raw).unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].display_name, "株式会社A");
        assert_eq!(list[0].alias.as_deref(), Some("alice@example.com"));
        assert!(list[0].recipient_did.is_none());
        assert_eq!(list[1].display_name, "株式会社B");
        assert!(list[1].recipient_did.as_deref().unwrap().starts_with("did:key:"));
        assert_eq!(list[1].public_keys.len(), 1);
    }

    #[test]
    fn public_copy_blocks_confidential_by_default_and_strips_public_prefix() {
        let md_conf = "---\nclassification_profile: nco-gov\nclassification_tags: [機密性2]\n---\n\n# 内部資料\n";
        let err = build_public_copy_bytes(md_conf.as_bytes(), "【機２】議事録.md", None, false);
        assert!(err.is_err());

        let md_pub = "---\nclassification_profile: nco-gov\nclassification_tags: [機密性1]\n---\n\n# 公表資料\n";
        let (clean, report, suggested) =
            build_public_copy_bytes(md_pub.as_bytes(), "【機１】公表資料.md", None, false).unwrap();
        assert!(report.classification_removed);
        assert_eq!(suggested, "公表資料.md");
        assert!(!String::from_utf8_lossy(&clean).contains("機密性1"));
    }

    #[test]
    fn distribution_pipeline_builds_encrypted_signed_copies_and_separates_handoff_secrets() {
        let md = b"# Quarterly Proposal\n\nConfidential details.\n";
        let recipients = parse_recipients_spec("Alpha Corp, alpha@example.com; Beta Org, did:key:z6MkpTHR8VNsBxYAAWHut2Geadd9jSwuBV8xRoAnwWsdvktH").unwrap();

        let mut opts = DistributionOptions::default();
        opts.classification_profile = Some("nco-gov".to_string());
        opts.classification_tags = vec!["機密性2".to_string(), "完全性2".to_string()];
        opts.embed_classification_label = true;
        opts.enforce_policy = true;
        opts.timestamp_label = "2026-12-07".to_string();
        opts.signing = Some(DistributionSigningConfig {
            format: DistributionSignatureFormat::Sshsig,
            seed: [7u8; 32],
            signer_label: "test-signer".to_string(),
            namespace: "file".to_string(),
            created_unix: 1_765_000_000,
            only_when_recommended: true,
        });

        let mut counter = 1u8;
        let mut det_rng = |buf: &mut [u8]| {
            for b in buf.iter_mut() {
                counter = counter.wrapping_mul(31).wrapping_add(17);
                *b = counter;
            }
        };

        let out = execute_distribution_package_pipeline(
            &DistributionPackageRequest {
                source_bytes: md,
                source_filename: "proposal.md",
                recipients: &recipients,
                opts,
                write_key_handoff: true,
                created_unix: 1_765_000_000,
            },
            &mut det_rng,
        )
        .unwrap();

        assert_eq!(out.batch.artifacts.len(), 2);
        assert_eq!(out.handoffs.len(), 2);
        // NCO 完全性2 triggers auto-signing via `only_when_recommended`.
        assert!(out.batch.artifacts.iter().all(|a| a.signature_bytes.is_some()));
        assert!(out.batch.manifest.signing_public_key.is_some());
        // Passwords must never appear in the audit manifest.
        let manifest_str = serde_json::to_string(&out.batch.manifest).unwrap();
        for art in &out.batch.artifacts {
            let pw = art.password.as_deref().expect("password encrypted");
            assert!(!manifest_str.contains(pw));
        }
        // Recipient with DID gets a soraneSend submission envelope too.
        assert!(out.handoffs[0].soranesend_submission.is_none());
        assert!(out.handoffs[1].soranesend_submission.is_some());

        // Browser ZIP packaging preserves root folder, manifest, signing key, and out-of-band handoffs.
        let (zip_name, zip_bytes) = build_distribution_package_zip("proposal.md", &out).unwrap();
        assert_eq!(zip_name, "distribution-proposal.zip");
        let archive = ibis_ooxml::zip::Archive::new(std::sync::Arc::from(zip_bytes)).unwrap();
        let names: Vec<&str> = archive.entries().iter().map(|e| e.name.as_str()).collect();
        assert!(names.contains(&"distribution-proposal/distribution-manifest.json"));
        assert!(names.contains(&"distribution-proposal/distribution-signing-key.pub"));
        assert_eq!(
            names
                .iter()
                .filter(|n| n.starts_with("distribution-proposal/out-of-band-handoff/handoff-"))
                .count(),
            2
        );
    }
}
