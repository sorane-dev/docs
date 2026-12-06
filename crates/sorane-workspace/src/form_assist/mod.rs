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
use ibis_doc_model::{
    Oid4vpRequest, SdJwtOptions, extract_sheet_claims, issue_sd_jwt,
    list_sd_jwt_disclosure_paths, present_existing_sd_jwt,
};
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
#[cfg(not(target_family = "wasm"))]
use ibis_formats::form_assist::{fill_pdf_form_values, inspect_pdf_form_fields};
use ibis_formats::verifier_batch::{
    BatchVerifyPolicy, BatchVerifyReport, VerifyVerdict, render_batch_verify_csv,
    render_batch_verify_json, render_batch_verify_sheet_md, verify_credential_batch,
};
use ibis_office_shell::vc_transport::{
    KeyRole, LoadedKey, generate_and_save_key, generate_random_nonce, load_issuer_key,
    load_or_create_holder_key, send_oid4vp_direct_post, validate_direct_post_uri,
};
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

type PdfInspectCache = Option<(PathBuf, Result<(bool, Vec<PdfFormFieldTarget>), String>)>;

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
    pub holder_key_is_sandbox: bool,
    pub issuer_key_label: String,
    pub issuer_key_is_sandbox: bool,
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
            holder_key_is_sandbox: true,
            issuer_key_label: String::new(),
            issuer_key_is_sandbox: true,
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
        let holder = load_or_create_holder_key();
        self.holder_key_label = format!("{} [{}]", holder.backend.label_ja(), holder.thumbprint);
        self.holder_key_is_sandbox = holder.backend.is_sandbox();

        let issuer = load_issuer_key().unwrap_or_else(LoadedKey::sandbox_issuer);
        self.issuer_key_label = format!("{} [{}]", issuer.backend.label_ja(), issuer.thumbprint);
        self.issuer_key_is_sandbox = issuer.backend.is_sandbox();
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
        bindings: ibis_doc_model::SheetClaimBindings,
        source_paths: Vec<String>,
    },
}

#[cfg(target_family = "wasm")]
async fn build_wasm_prepared_submission(
    inputs: WasmSubmissionInputs,
    req: &Oid4vpRequest,
    now: i64,
) -> Result<PreparedSubmission, String> {
    use ibis_doc_model::{
        assemble_kb_jwt_from_raw_sig, build_kb_jwt_signing_input,
        prepare_existing_sd_jwt_for_external_signer,
    };
    use ibis_office_shell::vc_transport::{
        KeyStorageBackend, load_webcrypto_holder_info, sign_with_webcrypto_holder,
    };

    req.presentation_audience()?;
    let (holder_jwk, holder_thumbprint) = load_webcrypto_holder_info().await?;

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
            let sig = sign_with_webcrypto_holder(&signing_input).await?;
            let kb = assemble_kb_jwt_from_raw_sig(&normalized, sd_hash, &signing_input, &sig);
            Ok(PreparedSubmission {
                vp_token: kb.vp_token,
                disclosed_fields: prep.disclosed_paths,
                source_paths,
                key_storage: KeyStorageBackend::WebCryptoIndexedDb.code().to_string(),
                holder_thumbprint,
                cnf_mismatch_warning: prep.holder_cnf_matches == Some(false),
            })
        }
        WasmSubmissionInputs::ActiveSheet {
            bindings,
            source_paths,
        } => {
            let issuer = LoadedKey::sandbox_issuer();
            let mut opts = SdJwtOptions::default();
            opts.default_iat = Some(now);
            opts.holder_public_jwk = Some(holder_jwk);
            let sd_out = issue_sd_jwt(&bindings, &opts, &issuer.key);
            let (normalized, sd_hash, signing_input) = build_kb_jwt_signing_input(
                &sd_out.sd_jwt_presentation,
                &req.client_id,
                &req.nonce,
                now,
            );
            let sig = sign_with_webcrypto_holder(&signing_input).await?;
            let kb = assemble_kb_jwt_from_raw_sig(&normalized, sd_hash, &signing_input, &sig);
            let disclosed_fields: Vec<String> = bindings
                .claims
                .iter()
                .filter(|c| !c.selective || c.disclose)
                .map(|c| c.path_str.clone())
                .collect();
            Ok(PreparedSubmission {
                vp_token: kb.vp_token,
                disclosed_fields,
                source_paths,
                key_storage: format!(
                    "holder:{}+issuer:sandbox_demo",
                    KeyStorageBackend::WebCryptoIndexedDb.code()
                ),
                holder_thumbprint,
                cnf_mismatch_warning: false,
            })
        }
    }
}

fn current_unix_timestamp() -> i64 {
    #[cfg(not(target_family = "wasm"))]
    {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(1_700_000_000)
    }
    #[cfg(target_family = "wasm")]
    {
        1_700_000_000
    }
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

#[cfg(not(target_family = "wasm"))]
fn non_clobbering_path(root: &std::path::Path, rel: &str) -> PathBuf {
    let base = root.join(rel);
    if !base.exists() {
        return base;
    }
    let parent = base.parent().unwrap_or(root);
    let stem = base
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("form");
    let ext = base.extension().and_then(|e| e.to_str()).unwrap_or("md");
    for n in 2..=99 {
        let cand = parent.join(format!("{stem}-{n}.{ext}"));
        if !cand.exists() {
            return cand;
        }
    }
    base
}
