// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork (contributed under the ibisOffice CLA, https://github.com/ibisjp/ibis-office/issues/226)
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Phase 1–3 Right-Dock Form Assist, VC Submission, and Verifier Batch BI panel for `SoraneWorkspace`.
//!
//! - **Fill mode (`入力`)**: connects Obsidian-style Vault profiles (`type: profile`) and received VCs
//!   (`.sd-jwt` / `.mdoc`) to **Spreadsheets (`.xlsx` / `.ods` / `.sheet.md`)**, **Documents
//!   (`.docx` content controls / legacy fields & `.md` `{{form:...}}`)**, and **PDF AcroForms (`.pdf`)**
//!   through a single unified IR and UI.
//! - **Structured Preview Reverse Links**: when viewing a `.sd-jwt` / `.mdoc` credential tab, offers
//!   1-click actions to jump to an open form for filling or present it via OID4VP.
//! - **Submit mode (`提出`)**: manages persistent desktop ES256 keys (outside Vault/Git), loads Vault
//!   `requests/*.req.md` or pasted `openid4vp://` requests, selectively re-presents Vault `.sd-jwt`
//!   credentials or active-sheet claims via `direct_post`, and records OKF `type: submission-receipt`
//!   notes with `[[Wiki links]]` under `submissions/`.
//! - **Verify mode (`検証`)**: batch-verifies all `.sd-jwt` / `.mdoc` credentials in the Vault against
//!   optional `requests/*.req.md` policies & Issuer public JWKs, and exports live formula-driven
//!   `.sheet.md` BI workbooks (`SORANE.JSONTABLE`, `COUNTIFS`, `SORANE.FIELDMATCH`), CSV, and JSON.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::PathBuf;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
#[cfg(not(target_family = "wasm"))]
use sorane_vc::{issue_sd_jwt, present_existing_sd_jwt};
#[cfg(target_family = "wasm")]
use sorane_vc::prepare_sd_jwt;
use sorane_vc::{Oid4vpRequest, SdJwtOptions, extract_sheet_claims, list_sd_jwt_disclosure_paths};
use ibis_formats::Kind;
use ibis_formats::binding_ir::{TrustLevel, VaultExtractedSource};
use ibis_formats::form_assist::{
    FieldProvenance, FieldStatus, FormEvaluation, FormMapping, PdfFormFieldTarget,
    PresentationRequestNote, SubmissionReceipt, VaultCredentialSummary, VaultProfile,
    build_flow_form_apply_commands, build_form_apply_command, current_date_ymd,
    current_utc_timestamp_iso, evaluate_flow_form_with_sources, evaluate_form_mapping_with_sources,
    evaluate_pdf_form_with_sources, infer_draft_form_mapping_from_sheet,
    render_submission_receipt_markdown, sha256_hex, starter_presentation_request_markdown,
    starter_profile_markdown, submission_receipt_relative_path,
    synthesize_form_mapping_from_sheet,
};
use ibis_formats::form_assist::{fill_pdf_form_values, inspect_pdf_form_fields};
use ibis_formats::verifier_batch::{
    BatchVerifyPolicy, BatchVerifyReport, VerifyVerdict, render_batch_verify_csv,
    render_batch_verify_json, render_batch_verify_sheet_md, verify_credential_batch,
};
#[cfg(not(target_family = "wasm"))]
use ibis_office_shell::vc_transport::{
    generate_and_save_key, load_holder_key, load_issuer_key, send_oid4vp_direct_post,
};
use ibis_office_shell::vc_transport::{KeyRole, generate_random_nonce, validate_direct_post_uri};
use ibis_office_shell::window_editors::WorkspaceEditorHost as _;

use crate::model::TabState;
use crate::workspace::SoraneWorkspace;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum FormAssistMode {
    #[default]
    Fill,
    Submit,
    Verify,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PdfInspectKey {
    #[cfg(not(target_family = "wasm"))]
    Path(PathBuf),
    #[cfg(target_family = "wasm")]
    Bytes {
        ptr: usize,
        len: usize,
    },
}

type PdfInspectCache = Option<(PdfInspectKey, Result<(bool, Vec<PdfFormFieldTarget>), String>)>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum FormAssistCardKind {
    #[default]
    MyNumber,
    DriverLicense,
    Passport,
}

impl FormAssistCardKind {
    pub const fn label_ja(self) -> &'static str {
        match self {
            Self::MyNumber => "マイナンバー",
            Self::DriverLicense => "運転免許証",
            Self::Passport => "パスポート",
        }
    }
}

#[derive(Clone, Debug)]
pub struct FormAssistState {
    pub mode: FormAssistMode,
    /// Selected profile path (`None` = use all Vault profiles).
    pub selected_profile_path: Option<String>,
    /// Selected form-mapping path (`None` = auto-detect best match).
    pub selected_mapping_path: Option<String>,
    /// Allow overwriting occupied cells / controls when applying candidates.
    pub allow_overwrite: bool,
    /// Selected Vault `.sd-jwt` path for Submit mode (`None` = active spreadsheet bindings).
    pub selected_credential_path: Option<String>,
    /// Disclosure toggle overrides for `selected_credential_path` (`path_str -> disclose`).
    pub credential_disclosures: BTreeMap<String, bool>,
    /// Cached disclosable `(path_str, display_val)` list for `selected_credential_path`.
    pub credential_disclosure_items: Vec<(String, String)>,
    /// Selected Vault `requests/*.req.md` path (`None` = use pasted `oid4vp_input`).
    pub selected_request_path: Option<String>,
    /// Editable OID4VP URI / JSON authorization request input.
    pub oid4vp_input: Entity<InputState>,
    /// Cached key display summaries (refreshed on open and key actions to avoid disk I/O per frame).
    pub holder_key_label: String,
    pub holder_key_missing: bool,
    pub issuer_key_label: String,
    pub issuer_key_missing: bool,
    /// True while an async `direct_post` HTTP request is in flight.
    pub submit_busy: bool,
    /// Most recently written `submissions/*.md` receipt path (absolute) for quick jump.
    pub last_receipt_path: Option<PathBuf>,
    /// Phase 3: cached AcroForm inspection result for the active PDF tab (avoids re-reading on repaint).
    pub cached_pdf_fields: RefCell<PdfInspectCache>,
    /// Phase 3: selected Vault `requests/*.req.md` policy for Verifier batch checks (`None` = all).
    pub verifier_request_path: Option<String>,
    /// Phase 3: optional trusted Issuer Public P-256 JWK JSON for Verifier batch checks.
    pub verifier_jwk_input: Entity<InputState>,
    /// Phase 3: most recent batch verification report.
    pub last_verify_report: Option<BatchVerifyReport>,
    /// Native PC/SC IC card reader panel state.
    pub card_panel_open: bool,
    pub card_kind: FormAssistCardKind,
    pub card_readers: Vec<String>,
    pub selected_card_reader: Option<String>,
    pub card_pin1_input: Entity<InputState>,
    pub card_pin2_input: Entity<InputState>,
    pub card_expiry_input: Entity<InputState>,
    pub card_busy: bool,
    /// Last action feedback message `(message, is_error)`.
    pub status_message: Option<(String, bool)>,
    procedure_error: Option<String>,
}

impl FormAssistState {
    pub fn new(window: &mut Window, cx: &mut Context<SoraneWorkspace>) -> Self {
        let oid4vp_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("openid4vp://?... または JSON 要求を貼り付け")
        });
        let verifier_jwk_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("任意: 信頼する Issuer 公開鍵 JWK JSON")
        });
        let card_pin1_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("暗証番号4桁 / PIN1 / 旅券番号")
        });
        let card_pin2_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("任意 PIN2 / 生年月日(YYMMDD)")
        });
        let card_expiry_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("有効期限(YYMMDD・旅券のみ)")
        });
        let mut state = Self {
            mode: FormAssistMode::Fill,
            selected_profile_path: None,
            selected_mapping_path: None,
            allow_overwrite: false,
            selected_credential_path: None,
            credential_disclosures: BTreeMap::new(),
            credential_disclosure_items: Vec::new(),
            selected_request_path: None,
            oid4vp_input,
            holder_key_label: String::new(),
            holder_key_missing: true,
            issuer_key_label: String::new(),
            issuer_key_missing: true,
            submit_busy: false,
            last_receipt_path: None,
            cached_pdf_fields: RefCell::new(None),
            verifier_request_path: None,
            verifier_jwk_input,
            last_verify_report: None,
            card_panel_open: false,
            card_kind: FormAssistCardKind::MyNumber,
            card_readers: Vec::new(),
            selected_card_reader: None,
            card_pin1_input,
            card_pin2_input,
            card_expiry_input,
            card_busy: false,
            status_message: None,
            procedure_error: None,
        };
        state.refresh_key_badges();
        state
    }

    pub fn refresh_key_badges(&mut self) {
        #[cfg(not(target_family = "wasm"))]
        {
            if let Some(holder) = load_holder_key() {
                self.holder_key_label =
                    format!("{} [{}]", holder.backend.label_ja(), holder.thumbprint);
                self.holder_key_missing = false;
            } else {
                self.holder_key_label = "未設定（鍵を作成してください）".to_string();
                self.holder_key_missing = true;
            }

            if let Some(issuer) = load_issuer_key() {
                self.issuer_key_label =
                    format!("{} [{}]", issuer.backend.label_ja(), issuer.thumbprint);
                self.issuer_key_missing = false;
            } else {
                self.issuer_key_label = "未設定（シート発行時に必要）".to_string();
                self.issuer_key_missing = true;
            }
        }
        #[cfg(target_family = "wasm")]
        {
            self.holder_key_label = "WebCrypto（未設定／未確認）".to_string();
            self.holder_key_missing = true;
            self.issuer_key_label = "WebCrypto（未設定／未確認）".to_string();
            self.issuer_key_missing = true;
        }
    }
}

enum ResolvedSheetMapping {
    Vault(FormMapping),
    Synthesized(FormMapping),
    HeuristicDraft(FormMapping),
    None,
}

struct PreparedSubmission {
    vp_token: String,
    disclosed_fields: Vec<String>,
    source_paths: Vec<String>,
    key_storage: String,
    holder_thumbprint: String,
    #[cfg(target_family = "wasm")]
    issuer_thumbprint: Option<String>,
    cnf_mismatch_warning: bool,
}

#[cfg(target_family = "wasm")]
enum WasmSubmissionInputs {
    ExistingSdJwt {
        raw_sd_jwt: String,
        selected_paths: Option<Vec<String>>,
        source_paths: Vec<String>,
    },
    ActiveSheet {
        bindings: sorane_vc::SheetClaimBindings,
        source_paths: Vec<String>,
    },
}

#[cfg(target_family = "wasm")]
async fn build_wasm_prepared_submission(
    inputs: WasmSubmissionInputs,
    req: &Oid4vpRequest,
    now: i64,
) -> Result<PreparedSubmission, String> {
    use sorane_vc::{
        assemble_kb_jwt_from_raw_sig, build_kb_jwt_signing_input,
        prepare_existing_sd_jwt_for_external_signer,
    };
    use ibis_office_shell::vc_transport::{
        KeyStorageBackend, load_webcrypto_key_info, sign_with_webcrypto_key,
    };

    req.presentation_audience()?;
    let (holder_jwk, holder_thumbprint) = load_webcrypto_key_info(KeyRole::Holder)
        .await?
        .ok_or_else(|| {
            "Holder 鍵が未設定です。先に「Holder 鍵を作成」を実行してください。".to_string()
        })?;

    match inputs {
        WasmSubmissionInputs::ExistingSdJwt {
            raw_sd_jwt,
            selected_paths,
            source_paths,
        } => {
            let prep = prepare_existing_sd_jwt_for_external_signer(
                &raw_sd_jwt,
                selected_paths.as_deref(),
                Some(&holder_jwk),
            )?;
            let (normalized, sd_hash, signing_input) =
                build_kb_jwt_signing_input(&prep.sd_jwt_without_kb, &req.client_id, &req.nonce, now);
            let sig = sign_with_webcrypto_key(KeyRole::Holder, signing_input.as_bytes()).await?;
            let kb = assemble_kb_jwt_from_raw_sig(&normalized, sd_hash, &signing_input, &sig);
            Ok(PreparedSubmission {
                vp_token: kb.vp_token,
                disclosed_fields: prep.disclosed_paths,
                source_paths,
                key_storage: KeyStorageBackend::WebCryptoIndexedDb.code().to_string(),
                holder_thumbprint,
                issuer_thumbprint: None,
                cnf_mismatch_warning: prep.holder_cnf_matches == Some(false),
            })
        }
        WasmSubmissionInputs::ActiveSheet {
            bindings,
            source_paths,
        } => {
            let (_issuer_jwk, issuer_thumbprint) = load_webcrypto_key_info(KeyRole::Issuer)
                .await?
                .ok_or_else(|| {
                    "Issuer 鍵が未設定です。先に「Issuer 鍵を作成」を実行してください。"
                        .to_string()
                })?;
            let mut opts = SdJwtOptions::default();
            opts.default_iat = Some(now);
            opts.holder_public_jwk = Some(holder_jwk);
            let prepared_sd = prepare_sd_jwt(&bindings, &opts);
            let sd_sig =
                sign_with_webcrypto_key(KeyRole::Issuer, prepared_sd.signing_input().as_bytes())
                    .await?;
            let sd_out = prepared_sd.finish(&sd_sig);
            let (normalized, sd_hash, signing_input) = build_kb_jwt_signing_input(
                &sd_out.sd_jwt_presentation,
                &req.client_id,
                &req.nonce,
                now,
            );
            let sig = sign_with_webcrypto_key(KeyRole::Holder, signing_input.as_bytes()).await?;
            let kb = assemble_kb_jwt_from_raw_sig(&normalized, sd_hash, &signing_input, &sig);
            let disclosed_fields: Vec<String> = bindings
                .claims
                .iter()
                .filter(|c| !c.selective || c.disclose)
                .map(|c| c.path_str.clone())
                .collect();
            let backend = KeyStorageBackend::WebCryptoIndexedDb.code();
            Ok(PreparedSubmission {
                vp_token: kb.vp_token,
                disclosed_fields,
                source_paths,
                key_storage: format!("holder:{backend}+issuer:{backend}"),
                holder_thumbprint,
                issuer_thumbprint: Some(issuer_thumbprint),
                cnf_mismatch_warning: false,
            })
        }
    }
}

fn current_unix_timestamp() -> i64 {
    (ibis_office_shell::clock::unix_millis() / 1000) as i64
}

fn is_markdown_path(path: Option<&std::path::Path>) -> bool {
    path.and_then(|p| p.extension())
        .and_then(|e| e.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("md") || ext.eq_ignore_ascii_case("markdown"))
}

mod actions;
mod render;
mod render_fill;
mod render_submit;
mod render_verify;
mod submit;

fn split_rel_stem_ext(file_name: &str) -> (&str, &str) {
    const COMPOUND_SUFFIXES: &[&str] = &[
        ".form-map.md",
        ".sheet.md",
        ".req.md",
        ".procedure.md",
        ".sd-jwt",
    ];
    let lower = file_name.to_ascii_lowercase();
    for suffix in COMPOUND_SUFFIXES {
        if lower.ends_with(suffix) && file_name.len() > suffix.len() {
            let cut = file_name.len() - suffix.len();
            return (&file_name[..cut], &file_name[cut..]);
        }
    }
    if let Some((stem, _ext)) = file_name.rsplit_once('.')
        && !stem.is_empty()
    {
        let cut = stem.len();
        return (&file_name[..cut], &file_name[cut..]);
    }
    (file_name, "")
}

#[cfg_attr(not(target_family = "wasm"), allow(dead_code))]
fn non_clobbering_web_rel(existing: &[String], rel: &str) -> String {
    let normalized = rel.replace('\\', "/").trim_start_matches('/').to_string();
    let has = |cand: &str| existing.iter().any(|f| f.eq_ignore_ascii_case(cand));
    if !has(&normalized) {
        return normalized;
    }
    let (dir, name) = match normalized.rsplit_once('/') {
        Some((d, n)) => (Some(d), n),
        None => (None, normalized.as_str()),
    };
    let (stem, suffix) = split_rel_stem_ext(name);
    for n in 2..=99 {
        let cand_name = format!("{stem}-{n}{suffix}");
        let cand = match dir {
            Some(d) => format!("{d}/{cand_name}"),
            None => cand_name,
        };
        if !has(&cand) {
            return cand;
        }
    }
    normalized
}

#[cfg(not(target_family = "wasm"))]
fn non_clobbering_path(root: &std::path::Path, rel: &str) -> PathBuf {
    let base = root.join(rel);
    if !base.exists() {
        return base;
    }
    let parent = base.parent().unwrap_or(root);
    let file_name = base
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("form.md");
    let (stem, suffix) = split_rel_stem_ext(file_name);
    for n in 2..=99 {
        let cand = parent.join(format!("{stem}-{n}{suffix}"));
        if !cand.exists() {
            return cand;
        }
    }
    base
}

impl SoraneWorkspace {
    /// Write a UTF-8 text file into the active Vault without clobbering existing files.
    /// On desktop this writes directly to disk and refreshes the Vault index; on WASM it
    /// hydrates the in-memory Web Vault index and persists via the active browser Vault
    /// backend (File System Access API / GitHub Vault / Google Drive Vault).
    pub(super) fn write_vault_text_file(
        &mut self,
        rel_hint: &str,
        content: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(String, PathBuf), String> {
        let Some(vault) = self.vault.clone() else {
            return Err("先に Vault フォルダを開いてください。".to_string());
        };
        #[cfg(not(target_family = "wasm"))]
        {
            let target = non_clobbering_path(vault.root(), rel_hint);
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|err| format!("フォルダ作成に失敗しました: {err}"))?;
            }
            std::fs::write(&target, content)
                .map_err(|err| format!("ファイル保存に失敗しました: {err}"))?;
            self.refresh_vault_folder(window, cx);
            let rel_created = self
                .vault
                .as_ref()
                .and_then(|v| v.relative_path_for(&target))
                .unwrap_or_else(|| rel_hint.replace('\\', "/"));
            Ok((rel_created, target))
        }
        #[cfg(target_family = "wasm")]
        {
            let _ = window;
            let rel_created = non_clobbering_web_rel(vault.files(), rel_hint);
            self.hydrate_web_vault_file(rel_created.clone(), content.to_string(), cx);
            ibis_office_shell::web::persist_web_vault_file(&rel_created, content.as_bytes());
            let target = vault.root().join(&rel_created);
            self.reveal_path_in_vault_tree(&target);
            Ok((rel_created, target))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::non_clobbering_web_rel;

    #[test]
    fn non_clobbering_web_rel_preserves_compound_vault_suffixes() {
        let existing = vec![
            "forms/expense.form-map.md".to_string(),
            "verifications/2026-12-09-vc-verify.sheet.md".to_string(),
            "requests/default.req.md".to_string(),
            "credentials/2026-12-09-sheet.sd-jwt".to_string(),
        ];
        assert_eq!(
            non_clobbering_web_rel(&existing, "forms/expense.form-map.md"),
            "forms/expense-2.form-map.md"
        );
        assert_eq!(
            non_clobbering_web_rel(&existing, "verifications/2026-12-09-vc-verify.sheet.md"),
            "verifications/2026-12-09-vc-verify-2.sheet.md"
        );
        assert_eq!(
            non_clobbering_web_rel(&existing, "requests/default.req.md"),
            "requests/default-2.req.md"
        );
        assert_eq!(
            non_clobbering_web_rel(&existing, "credentials/2026-12-09-sheet.sd-jwt"),
            "credentials/2026-12-09-sheet-2.sd-jwt"
        );
        assert_eq!(
            non_clobbering_web_rel(&existing, "profiles/personal.md"),
            "profiles/personal.md"
        );
    }
}
