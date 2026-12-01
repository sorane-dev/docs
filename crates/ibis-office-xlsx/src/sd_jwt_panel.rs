// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! データ > 提出・証明 (SD-JWT / VC) パネル.
//! 役割ごとに 3 タブ（提出 / 発行 / 検証・読込）を分離し、デモ鍵使用時は Sandbox バッジを明示する。

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::input::InputState;
use gpui_kit::component::{Sizable as _, h_flex, v_flex};
use gpui_kit::*;
use ibis_doc_model::{
    BoundClaim, CellRange, Es256KeyPair, KeyBindingJwtOutput, MdocOptions, MdocOutput,
    Oid4vpRequest, ParsedCredentialFormat, SdJwtOptions, SdJwtOutput, SdJwtSchema,
    SdJwtTemplateKind, SheetClaimBindings, VcCredentialSummary, VcTreeNode,
    bind_range_as_sd_claim_commands, build_sd_jwt_template_commands, build_vc_claim_tree,
    build_vc_claim_tree_from_parsed, extract_sheet_claims, issue_mdoc, issue_sd_jwt,
    parse_mdoc_text, parse_sd_jwt,
};

use crate::ext::*;
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
use crate::prefill_panel::PrefillPanelCrate as _;
use crate::shell::chrome::SidebarPanel;
use crate::shell::editor::SlideEditor;
use crate::shell::i18n::{format as tr_format, text};
use crate::shell::palette::rgb;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(crate) enum SdJwtRoleTab {
    #[default]
    Present,
    Issue,
    Verify,
}

/// Shown whenever the panel cannot build or hand out a vp_token because the request names no real verifier.
const MISSING_AUDIENCE_MESSAGE: &str =
    "提出先（OID4VP 要求の client_id）がないため、vp_token は作成していません。client_id を含む OID4VP 要求を貼り付けてください。";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct VerifiedCredentialSummary {
    pub(crate) format: String,
    pub(crate) vct_or_doctype: String,
    pub(crate) issuer: String,
    pub(crate) digests_verified: usize,
    pub(crate) digests_total: usize,
    pub(crate) signature_status: String,
    pub(crate) signature_invalid: bool,
}

pub(crate) fn current_unix_timestamp() -> i64 {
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

pub(crate) struct SdJwtPanel {
    pub(crate) active_tab: SdJwtRoleTab,
    pub(crate) iss: Entity<InputState>,
    pub(crate) vct: Entity<InputState>,
    pub(crate) issuer_jwk: Entity<InputState>,
    pub(crate) bind_path: Entity<InputState>,
    pub(crate) schema_json: Entity<InputState>,
    pub(crate) import_token: Entity<InputState>,
    pub(crate) oid4vp_request: Entity<InputState>,
    pub(crate) include_cnf: bool,
    pub(crate) using_sandbox_keys: bool,
    pub(crate) holder_key_info: String,
    pub(crate) issuer_key_info: String,
    pub(crate) direct_post_busy: bool,
    pub(crate) bindings: SheetClaimBindings,
    pub(crate) output: Option<SdJwtOutput>,
    pub(crate) kb_output: Option<KeyBindingJwtOutput>,
    pub(crate) mdoc_output: Option<MdocOutput>,
    pub(crate) last_verified: Option<VerifiedCredentialSummary>,
    pub(crate) verified_tree: Vec<VcTreeNode>,
    pub(crate) collapsed_tree_paths: BTreeSet<String>,
    pub(crate) show_disclosed_json: bool,
    pub(crate) message: String,
    pub(crate) is_error: bool,
    pub(crate) ui: Rc<RefCell<BTreeMap<String, Bounds<Pixels>>>>,
}

fn format_bound_claim_line(c: &BoundClaim) -> String {
    let mode = if c.selective {
        if c.disclose {
            text("xlsx.sd-jwt.tag-disclose")
        } else {
            text("xlsx.sd-jwt.tag-hidden")
        }
    } else {
        text("xlsx.sd-jwt.tag-fixed")
    };
    format!("{mode} {} = {}", c.path_str, c.value.to_json())
}

#[ibis_office_macros::editor_ext(SdJwtPanelExt)]
impl SlideEditor {
    pub fn open_sd_jwt_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_cell_edit(cx);
        let iss = cx.new(|cx| {
            let mut s = InputState::new(window, cx);
            s.set_value("https://issuer.example.com", window, cx);
            s
        });
        let vct = cx.new(|cx| {
            let mut s = InputState::new(window, cx);
            s.set_value(
                "https://credentials.example.com/identity_credential",
                window,
                cx,
            );
            s
        });
        let issuer_jwk = cx.new(|cx| InputState::new(window, cx));
        let bind_path = cx.new(|cx| InputState::new(window, cx));
        let schema_json = cx.new(|cx| InputState::new(window, cx));
        let import_token = cx.new(|cx| InputState::new(window, cx));
        let oid4vp_request = cx.new(|cx| InputState::new(window, cx));
        let slide = self.current_slide;
        let bindings = extract_sheet_claims(self.presentation(), slide).unwrap_or(
            SheetClaimBindings {
                slide,
                claims: Vec::new(),
                disclosures: BTreeMap::new(),
            },
        );
        let active_tab = if bindings.claims.is_empty() {
            SdJwtRoleTab::Issue
        } else {
            SdJwtRoleTab::Present
        };
        let now = current_unix_timestamp();
        let holder_loaded = crate::shell::vc_transport::load_or_create_holder_key();
        let issuer_loaded = crate::shell::vc_transport::load_issuer_key()
            .unwrap_or_else(crate::shell::vc_transport::LoadedKey::sandbox_issuer);
        let mut options = SdJwtOptions::default();
        options.default_iat = Some(now);
        options.holder_public_jwk = Some(holder_loaded.key.to_public_jwk());
        let sd_out = issue_sd_jwt(&bindings, &options, &issuer_loaded.key);
        let mdoc_out = issue_mdoc(&bindings, &MdocOptions::default(), &issuer_loaded.key);
        // No OID4VP request yet, so no verifier to bind a KB-JWT to: the vp_token is built when the SD-JWT is
        // issued again with a request pasted.
        let using_sandbox_keys =
            issuer_loaded.backend.is_sandbox() || holder_loaded.backend.is_sandbox();
        let holder_key_info = format!(
            "{} [{}]",
            holder_loaded.backend.label_ja(),
            holder_loaded.thumbprint
        );
        let issuer_key_info = format!(
            "{} [{}]",
            issuer_loaded.backend.label_ja(),
            issuer_loaded.thumbprint
        );

        let panel = SdJwtPanel {
            active_tab,
            iss,
            vct,
            issuer_jwk,
            bind_path,
            schema_json,
            import_token,
            oid4vp_request,
            include_cnf: true,
            using_sandbox_keys,
            holder_key_info,
            issuer_key_info,
            direct_post_busy: false,
            bindings,
            output: Some(sd_out),
            kb_output: None,
            mdoc_output: Some(mdoc_out),
            last_verified: None,
            verified_tree: Vec::new(),
            collapsed_tree_paths: BTreeSet::new(),
            show_disclosed_json: false,
            message: String::new(),
            is_error: false,
            ui: Default::default(),
        };
        let state = self.wb_mut();
        state.close_settings();
        state.panels.sd_jwt = Some(panel);
        self.sidebar_open = true;
        cx.notify();
    }

    pub(crate) fn regenerate_sd_jwt(&mut self, cx: &mut Context<Self>) {
        let Some(p) = self.sheet_state().and_then(|s| s.panels.sd_jwt.as_ref()) else {
            return;
        };
        let iss_val = p.iss.read(cx).value().trim().to_string();
        let vct_val = p.vct.read(cx).value().trim().to_string();
        let jwk_val = p.issuer_jwk.read(cx).value().trim().to_string();
        let oid4vp_val = p.oid4vp_request.read(cx).value().trim().to_string();
        let include_cnf = p.include_cnf;

        let (key, using_demo_issuer, issuer_key_info) = if jwk_val.is_empty() {
            let loaded = crate::shell::vc_transport::load_issuer_key()
                .unwrap_or_else(crate::shell::vc_transport::LoadedKey::sandbox_issuer);
            let info = format!("{} [{}]", loaded.backend.label_ja(), loaded.thumbprint);
            let sandbox = loaded.backend.is_sandbox();
            (loaded.key, sandbox, info)
        } else {
            match Es256KeyPair::from_jwk_json(&jwk_val) {
                Some(k) => {
                    let info = format!("手入力 JWK [{}]", k.thumbprint_short());
                    (k, false, info)
                }
                None => {
                    if let Some(panel) = self.wb_mut().panels.sd_jwt.as_mut() {
                        panel.message = text("xlsx.sd-jwt.invalid-jwk").to_string();
                        panel.is_error = true;
                    }
                    cx.notify();
                    return;
                }
            }
        };

        // The KB-JWT is only built for a real verifier (the pasted request's client_id); without one the
        // panel shows the SD-JWT but no vp_token, instead of one bound to a placeholder audience.
        let parsed_req = Oid4vpRequest::parse(&oid4vp_val);
        let audience = parsed_req
            .as_ref()
            .and_then(|r| r.presentation_audience().ok().map(|aud| (aud.to_string(), r.nonce.clone())));

        let slide = self.current_slide;
        let bindings = extract_sheet_claims(self.presentation(), slide).unwrap_or(
            SheetClaimBindings {
                slide,
                claims: Vec::new(),
                disclosures: BTreeMap::new(),
            },
        );
        let now = current_unix_timestamp();
        let holder_loaded = crate::shell::vc_transport::load_or_create_holder_key();
        let holder_key_info = format!(
            "{} [{}]",
            holder_loaded.backend.label_ja(),
            holder_loaded.thumbprint
        );
        let mut options = SdJwtOptions::default();
        options.default_iat = Some(now);
        options.default_iss = if iss_val.is_empty() {
            None
        } else {
            Some(iss_val)
        };
        options.default_vct = if vct_val.is_empty() {
            None
        } else {
            Some(vct_val)
        };
        options.holder_public_jwk = if include_cnf {
            Some(holder_loaded.key.to_public_jwk())
        } else {
            None
        };
        let mut mdoc_opts = MdocOptions::default();
        if let Some(ref vct) = options.default_vct {
            mdoc_opts.doc_type = vct.clone();
        }
        let mdoc_output = issue_mdoc(&bindings, &mdoc_opts, &key);
        let output = issue_sd_jwt(&bindings, &options, &key);
        let kb_output = audience
            .as_ref()
            .map(|(aud, nonce)| output.attach_key_binding(aud, nonce, now, &holder_loaded.key));
        let using_sandbox_keys =
            using_demo_issuer || (include_cnf && holder_loaded.backend.is_sandbox());
        if let Some(panel) = self.wb_mut().panels.sd_jwt.as_mut() {
            panel.bindings = bindings;
            panel.using_sandbox_keys = using_sandbox_keys;
            panel.holder_key_info = holder_key_info;
            panel.issuer_key_info = issuer_key_info;
            panel.output = Some(output);
            let missing_audience = kb_output.is_none();
            panel.kb_output = kb_output;
            panel.mdoc_output = Some(mdoc_output);
            panel.message = if missing_audience {
                MISSING_AUDIENCE_MESSAGE.to_string()
            } else {
                String::new()
            };
            panel.is_error = false;
        }
        cx.notify();
    }

    pub(crate) fn apply_sd_jwt_template(
        &mut self,
        kind: SdJwtTemplateKind,
        cx: &mut Context<Self>,
    ) {
        self.commit_cell_edit(cx);
        let slide = self.current_slide;
        let cmds = build_sd_jwt_template_commands(self.presentation(), slide, kind);
        if !cmds.is_empty() {
            self.run_sheet(cmds, cx);
        }
        self.regenerate_sd_jwt(cx);
        if let Some(panel) = self.wb_mut().panels.sd_jwt.as_mut() {
            panel.message = text("xlsx.sd-jwt.template-applied").to_string();
            panel.is_error = false;
        }
        cx.notify();
    }

    pub(crate) fn infer_sd_jwt_schema(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.commit_cell_edit(cx);
        let slide = self.current_slide;
        let Some(schema) = SdJwtSchema::infer_from_sheet(self.presentation(), slide, None) else {
            if let Some(panel) = self.wb_mut().panels.sd_jwt.as_mut() {
                panel.message = text("xlsx.sd-jwt.no-claims").to_string();
                panel.is_error = true;
            }
            cx.notify();
            return;
        };
        let json = schema.to_json_pretty();
        let schema_entity = self
            .sheet_state()
            .and_then(|s| s.panels.sd_jwt.as_ref())
            .map(|p| p.schema_json.clone());
        if let Some(entity) = schema_entity {
            entity.update(cx, |s, cx| s.set_value(json, window, cx));
        }
        if let Some(panel) = self.wb_mut().panels.sd_jwt.as_mut() {
            panel.message = text("xlsx.sd-jwt.schema-inferred").to_string();
            panel.is_error = false;
        }
        cx.notify();
    }

    pub(crate) fn apply_sd_jwt_schema(&mut self, cx: &mut Context<Self>) {
        self.commit_cell_edit(cx);
        let Some(p) = self.sheet_state().and_then(|s| s.panels.sd_jwt.as_ref()) else {
            return;
        };
        let raw_json = p.schema_json.read(cx).value().to_string();
        let schema = match SdJwtSchema::from_json(&raw_json) {
            Ok(s) => s,
            Err(err) => {
                if let Some(panel) = self.wb_mut().panels.sd_jwt.as_mut() {
                    panel.message = err;
                    panel.is_error = true;
                }
                cx.notify();
                return;
            }
        };
        let slide = self.current_slide;
        let cmds = schema.build_sheet_commands(self.presentation(), slide);
        if !cmds.is_empty() {
            self.run_sheet(cmds, cx);
        }
        self.regenerate_sd_jwt(cx);
        if let Some(panel) = self.wb_mut().panels.sd_jwt.as_mut() {
            panel.message = text("xlsx.sd-jwt.schema-applied").to_string();
            panel.is_error = false;
        }
        cx.notify();
    }

    pub(crate) fn import_sd_jwt_or_mdoc(&mut self, cx: &mut Context<Self>) {
        self.commit_cell_edit(cx);
        let Some(p) = self.sheet_state().and_then(|s| s.panels.sd_jwt.as_ref()) else {
            return;
        };
        let raw = p.import_token.read(cx).value().trim().to_string();
        let jwk_raw = p.issuer_jwk.read(cx).value().trim().to_string();
        let jwk_opt = (!jwk_raw.is_empty()).then_some(jwk_raw.as_str());

        let parsed_res = if raw.contains('~') || raw.contains('.') {
            parse_sd_jwt(&raw, jwk_opt)
        } else {
            parse_mdoc_text(&raw, jwk_opt)
        };

        let parsed = match parsed_res {
            Ok(p) => p,
            Err(err) => {
                if let Some(panel) = self.wb_mut().panels.sd_jwt.as_mut() {
                    panel.last_verified = None;
                    panel.message = err;
                    panel.is_error = true;
                }
                cx.notify();
                return;
            }
        };

        let slide = self.current_slide;
        let cmds = parsed.build_sheet_commands(self.presentation(), slide);
        if !cmds.is_empty() {
            self.run_sheet(cmds, cx);
        }
        self.regenerate_sd_jwt(cx);

        let fmt_str = match parsed.format {
            ParsedCredentialFormat::SdJwt => "SD-JWT",
            ParsedCredentialFormat::Mdoc => "mDOC",
        };
        let verified_str = parsed.digests_verified.to_string();
        let total_str = parsed.digests_total.to_string();
        let sig_str = match parsed.signature_valid {
            Some(true) => "OK",
            Some(false) => "INVALID",
            None => "N/A",
        };
        let summary = VerifiedCredentialSummary {
            format: fmt_str.to_string(),
            vct_or_doctype: if parsed.vct_or_doctype.is_empty() {
                "-".to_string()
            } else {
                parsed.vct_or_doctype.clone()
            },
            issuer: parsed.issuer.clone().unwrap_or_else(|| "-".to_string()),
            digests_verified: parsed.digests_verified,
            digests_total: parsed.digests_total,
            signature_status: sig_str.to_string(),
            signature_invalid: parsed.signature_valid == Some(false),
        };
        let msg = tr_format(
            "xlsx.sd-jwt.import-ok",
            &[
                ("format", &fmt_str),
                ("verified", &verified_str),
                ("total", &total_str),
                ("sig", &sig_str),
            ],
        );
        let verified_tree = build_vc_claim_tree_from_parsed(&parsed);
        if let Some(panel) = self.wb_mut().panels.sd_jwt.as_mut() {
            panel.last_verified = Some(summary);
            panel.verified_tree = verified_tree;
            panel.message = msg;
            panel.is_error = parsed.signature_valid == Some(false);
        }
        cx.notify();
    }

    pub(crate) fn bind_selection_to_sd_jwt(&mut self, selective: bool, cx: &mut Context<Self>) {
        self.commit_cell_edit(cx);
        let Some(p) = self.sheet_state().and_then(|s| s.panels.sd_jwt.as_ref()) else {
            return;
        };
        let mut raw_path = p.bind_path.read(cx).value().trim().to_string();
        let range = self.selected_range().or_else(|| {
            let (col, row) = self.current_cell()?;
            Some(CellRange {
                first_row: row,
                first_column: col,
                last_row: row,
                last_column: col,
            })
        });
        let Some(range) = range else {
            if let Some(panel) = self.wb_mut().panels.sd_jwt.as_mut() {
                panel.message = text("xlsx.sd-jwt.bind-error").to_string();
                panel.is_error = true;
            }
            cx.notify();
            return;
        };

        // If `bind_path` is left empty and there is a label in the cell to the left, infer from it.
        if raw_path.is_empty() && range.first_column > 0 {
            if let Some((_, sheet)) = self.current_sheet()
                && let Some(left_cell) = sheet.cell(range.first_row, range.first_column - 1)
            {
                let t = left_cell.text.trim();
                if let (Some(open), Some(close)) = (t.rfind('('), t.rfind(')'))
                    && open + 1 < close
                {
                    raw_path = t[open + 1..close].trim().to_string();
                } else if !t.is_empty() {
                    raw_path = t.to_string();
                }
            }
        }

        let slide = self.current_slide;
        let Some((full_name, cmds)) =
            bind_range_as_sd_claim_commands(self.presentation(), slide, range, &raw_path, selective)
        else {
            if let Some(panel) = self.wb_mut().panels.sd_jwt.as_mut() {
                panel.message = text("xlsx.sd-jwt.bind-error").to_string();
                panel.is_error = true;
            }
            cx.notify();
            return;
        };

        self.run_sheet(cmds, cx);
        self.regenerate_sd_jwt(cx);
        let msg = tr_format("xlsx.sd-jwt.bound-status", &[("name", &full_name)]);
        if let Some(panel) = self.wb_mut().panels.sd_jwt.as_mut() {
            panel.message = msg;
            panel.is_error = false;
        }
        cx.notify();
    }

    pub(crate) fn toggle_sd_jwt_claim_disclose(&mut self, path_str: &str, cx: &mut Context<Self>) {
        let slide = self.current_slide;
        if let Some(bindings) = extract_sheet_claims(self.presentation(), slide) {
            let cmds = bindings.toggle_claim_disclose_commands(self.presentation(), path_str);
            if !cmds.is_empty() {
                self.run_sheet(cmds, cx);
            }
        }
        self.regenerate_sd_jwt(cx);
    }

    pub(crate) fn apply_minimal_disclosure(&mut self, cx: &mut Context<Self>) {
        let slide = self.current_slide;
        if let Some(bindings) = extract_sheet_claims(self.presentation(), slide) {
            let mut cmds = Vec::new();
            for c in &bindings.claims {
                if !c.selective {
                    continue;
                }
                let keep = matches!(
                    c.path_str.as_str(),
                    "name" | "birth_date" | "birthdate" | "given_name" | "family_name" | "surname" | "given_names"
                );
                if c.disclose != keep {
                    cmds.extend(bindings.toggle_claim_disclose_commands(self.presentation(), &c.path_str));
                }
            }
            if !cmds.is_empty() {
                self.run_sheet(cmds, cx);
            }
        }
        self.regenerate_sd_jwt(cx);
    }

    pub(crate) fn toggle_tree_collapse(&mut self, path: &str, cx: &mut Context<Self>) {
        if let Some(panel) = self.wb_mut().panels.sd_jwt.as_mut() {
            if !panel.collapsed_tree_paths.remove(path) {
                panel.collapsed_tree_paths.insert(path.to_string());
            }
        }
        cx.notify();
    }

    pub(crate) fn apply_oid4vp_request(&mut self, cx: &mut Context<Self>) {
        let Some(p) = self.sheet_state().and_then(|s| s.panels.sd_jwt.as_ref()) else {
            return;
        };
        let raw_req = p.oid4vp_request.read(cx).value().trim().to_string();
        let Some(req) = Oid4vpRequest::parse(&raw_req) else {
            if let Some(panel) = self.wb_mut().panels.sd_jwt.as_mut() {
                panel.message = text("xlsx.sd-jwt.invalid-oid4vp").to_string();
                panel.is_error = true;
            }
            cx.notify();
            return;
        };

        let slide = self.current_slide;
        if let Some(bindings) = extract_sheet_claims(self.presentation(), slide)
            && !req.requested_claims.is_empty()
        {
            let req_refs: Vec<&str> = req.requested_claims.iter().map(String::as_str).collect();
            let cmds = bindings.set_disclose_commands(self.presentation(), &req_refs, true);
            if !cmds.is_empty() {
                self.run_sheet(cmds, cx);
            }
        }

        self.regenerate_sd_jwt(cx);
        let count_str = req.requested_claims.len().to_string();
        let applied_msg = tr_format(
            "xlsx.sd-jwt.oid4vp-applied",
            &[("aud", &req.client_id), ("count", &count_str)],
        );
        if let Some(panel) = self.wb_mut().panels.sd_jwt.as_mut() {
            if panel.kb_output.is_some() {
                panel.message = applied_msg;
                panel.is_error = false;
            } else {
                // The request parsed but names no real verifier, so no vp_token was built: say so.
                panel.message = MISSING_AUDIENCE_MESSAGE.to_string();
                panel.is_error = true;
            }
        }
        cx.notify();
    }

    pub(crate) fn send_sd_jwt_direct_post(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.regenerate_sd_jwt(cx);
        let Some(p) = self.sheet_state().and_then(|s| s.panels.sd_jwt.as_ref()) else {
            return;
        };
        if p.direct_post_busy {
            return;
        }
        let raw_req = p.oid4vp_request.read(cx).value().trim().to_string();
        let Some(req) = Oid4vpRequest::parse(&raw_req) else {
            if let Some(panel) = self.wb_mut().panels.sd_jwt.as_mut() {
                panel.message = text("xlsx.sd-jwt.invalid-oid4vp").to_string();
                panel.is_error = true;
            }
            cx.notify();
            return;
        };
        let Some(response_uri) = req.response_uri.clone() else {
            if let Some(panel) = self.wb_mut().panels.sd_jwt.as_mut() {
                panel.message = "OID4VP 要求に response_uri が含まれていません。".to_string();
                panel.is_error = true;
            }
            cx.notify();
            return;
        };
        if let Err(err) = crate::shell::vc_transport::validate_direct_post_uri(&response_uri) {
            if let Some(panel) = self.wb_mut().panels.sd_jwt.as_mut() {
                panel.message = err;
                panel.is_error = true;
            }
            cx.notify();
            return;
        }
        let Some(vp_token) = p.kb_output.as_ref().map(|k| k.vp_token.clone()) else {
            if let Some(panel) = self.wb_mut().panels.sd_jwt.as_mut() {
                panel.message = MISSING_AUDIENCE_MESSAGE.to_string();
                panel.is_error = true;
            }
            cx.notify();
            return;
        };
        let form_body = req.build_direct_post_body(&vp_token);
        if let Some(panel) = self.wb_mut().panels.sd_jwt.as_mut() {
            panel.direct_post_busy = true;
            panel.message = format!("送信中: {response_uri}");
            panel.is_error = false;
        }
        cx.notify();

        cx.spawn_in(window, async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    crate::shell::vc_transport::send_oid4vp_direct_post(&response_uri, &form_body)
                })
                .await;
            let _ = this.update_in(cx, |editor, _, cx| {
                if let Some(panel) = editor.wb_mut().panels.sd_jwt.as_mut() {
                    panel.direct_post_busy = false;
                    match res {
                        Ok(outcome) if (200..300).contains(&outcome.status) => {
                            let extra = outcome
                                .redirect_uri
                                .as_deref()
                                .map(|r| format!(" · redirect_uri={r}"))
                                .unwrap_or_default();
                            panel.message = format!(
                                "OID4VP direct_post 送信完了 (HTTP {}){extra}",
                                outcome.status
                            );
                            panel.is_error = false;
                        }
                        Ok(outcome) => {
                            panel.message = format!(
                                "提出先がエラーを返しました (HTTP {}): {}",
                                outcome.status,
                                outcome.body.trim()
                            );
                            panel.is_error = true;
                        }
                        Err(err) => {
                            panel.message = err;
                            panel.is_error = true;
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn generate_persistent_issuer_key(&mut self, cx: &mut Context<Self>) {
        match crate::shell::vc_transport::generate_and_save_key(
            crate::shell::vc_transport::KeyRole::Issuer,
        ) {
            Ok(loaded) => {
                self.regenerate_sd_jwt(cx);
                if let Some(panel) = self.wb_mut().panels.sd_jwt.as_mut() {
                    panel.message = format!(
                        "永続発行鍵を生成しました ({} [{}])",
                        loaded.backend.label_ja(),
                        loaded.thumbprint
                    );
                    panel.is_error = false;
                }
            }
            Err(err) => {
                if let Some(panel) = self.wb_mut().panels.sd_jwt.as_mut() {
                    panel.message = err;
                    panel.is_error = true;
                }
            }
        }
        cx.notify();
    }

    pub(crate) fn clear_persistent_issuer_key(&mut self, cx: &mut Context<Self>) {
        let _ = crate::shell::vc_transport::clear_key(crate::shell::vc_transport::KeyRole::Issuer);
        self.regenerate_sd_jwt(cx);
        if let Some(panel) = self.wb_mut().panels.sd_jwt.as_mut() {
            panel.message = "永続発行鍵を削除し、Sandbox モードに戻しました。".to_string();
            panel.is_error = false;
        }
        cx.notify();
    }

    pub fn sd_jwt_panel(&mut self, cx: &mut Context<Self>) -> Option<SidebarPanel> {
        let p = self.sheet_state()?.panels.sd_jwt.as_ref()?;
        let active_tab = p.active_tab;
        let include_cnf = p.include_cnf;
        let using_sandbox_keys = p.using_sandbox_keys;
        let holder_key_info = p.holder_key_info.clone();
        let issuer_key_info = p.issuer_key_info.clone();
        let direct_post_busy = p.direct_post_busy;
        let parsed_oid4vp_uri = Oid4vpRequest::parse(p.oid4vp_request.read(cx).value().trim())
            .and_then(|r| r.response_uri);
        let last_verified = p.last_verified.clone();
        let verified_tree = p.verified_tree.clone();
        let collapsed_paths = p.collapsed_tree_paths.clone();
        let show_disclosed_json = p.show_disclosed_json;
        let iss_str = p.iss.read(cx).value().trim().to_string();
        let vct_str = p.vct.read(cx).value().trim().to_string();
        let card_summary = VcCredentialSummary::from_bindings(&p.bindings, &iss_str, &vct_str);
        let claim_tree = build_vc_claim_tree(&p.bindings);
        let total_claims = p.bindings.claims.len();
        let disclosed_count = p
            .bindings
            .claims
            .iter()
            .filter(|c| !c.selective || c.disclose)
            .count();
        let claims: Vec<(String, bool, bool, String)> = p
            .bindings
            .claims
            .iter()
            .map(|c| {
                (
                    c.path_str.clone(),
                    c.selective,
                    c.disclose,
                    format_bound_claim_line(c),
                )
            })
            .collect();
        let presentation_token = p
            .output
            .as_ref()
            .map(|o| o.sd_jwt_presentation.clone())
            .unwrap_or_default();
        let full_token = p
            .output
            .as_ref()
            .map(|o| o.sd_jwt_all.clone())
            .unwrap_or_default();
        let payload_json = p
            .output
            .as_ref()
            .map(|o| o.payload_json.clone())
            .unwrap_or_default();
        let disclosed_json_pretty = p
            .output
            .as_ref()
            .map(|o| o.disclosed_claims.to_json_pretty())
            .unwrap_or_default();
        let message = p.message.clone();
        let is_error = p.is_error;

        let mark = |id: &str, child: AnyElement| {
            let ui = p.ui.clone();
            let id = id.to_string();
            div()
                .relative()
                .child(child)
                .child(
                    canvas(
                        |_, _, _| {},
                        move |bounds, _, _, _| {
                            ui.borrow_mut().insert(id.clone(), bounds);
                        },
                    )
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full(),
                )
                .into_any_element()
        };

        let role_button = |id: &'static str, label_key: &'static str, tab: SdJwtRoleTab| {
            let btn = crate::shell::chrome::action_button(id)
                .small()
                .label(text(label_key))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(panel) = this.wb_mut().panels.sd_jwt.as_mut() {
                        panel.active_tab = tab;
                    }
                    cx.notify();
                }));
            if active_tab == tab { btn.primary() } else { btn }
        };

        let mut body = v_flex()
            .gap_2()
            .px(px(16.))
            .py(px(8.))
            .p_0()
            // Role switcher: Submit (Holder) | Issue (Issuer) | Verify & Import
            .child(
                h_flex()
                    .gap_1()
                    .flex_wrap()
                    .child(role_button(
                        "sd-jwt-tab-present",
                        "xlsx.sd-jwt.tab-present",
                        SdJwtRoleTab::Present,
                    ))
                    .child(role_button(
                        "sd-jwt-tab-issue",
                        "xlsx.sd-jwt.tab-issue",
                        SdJwtRoleTab::Issue,
                    ))
                    .child(role_button(
                        "sd-jwt-tab-verify",
                        "xlsx.sd-jwt.tab-verify",
                        SdJwtRoleTab::Verify,
                    )),
            );

        if active_tab != SdJwtRoleTab::Verify {
            body = body.child(
                div()
                    .text_xs()
                    .text_color(rgb(0x4A5568))
                    .child(SharedString::from(format!(
                        "Holder 鍵: {holder_key_info} · Issuer 鍵: {issuer_key_info}"
                    ))),
            );
        }

        if using_sandbox_keys && active_tab != SdJwtRoleTab::Verify {
            body = body.child(
                v_flex()
                    .gap_1()
                    .p(px(8.))
                    .rounded(px(6.))
                    .bg(rgb(0xFFF8E1))
                    .border_1()
                    .border_color(rgb(0xF0C36D))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(0x8A5A00))
                            .child(text("xlsx.sd-jwt.sandbox-badge")),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(0x6D4C00))
                            .child(text("xlsx.sd-jwt.sandbox-note")),
                    ),
            );
        }

        match active_tab {
            SdJwtRoleTab::Present => {
                // OID4VP request input right up front for Holder presentation
                let mut req_actions = h_flex().gap_2().flex_wrap().child(
                    crate::shell::chrome::action_button("sd-jwt-apply-oid4vp")
                        .small()
                        .label(text("xlsx.sd-jwt.apply-oid4vp"))
                        .on_click(cx.listener(|this, _, _, cx| this.apply_oid4vp_request(cx))),
                );
                if parsed_oid4vp_uri.is_some() {
                    req_actions = req_actions.child(
                        crate::shell::chrome::action_button("sd-jwt-send-direct-post")
                            .primary()
                            .small()
                            .label(if direct_post_busy {
                                "送信中…"
                            } else {
                                "OID4VP 送信 (direct_post)"
                            })
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.send_sd_jwt_direct_post(window, cx)
                            })),
                    );
                }
                body = body
                    .child(div().text_sm().child(text("xlsx.sd-jwt.oid4vp-request")))
                    .child(mark(
                        "oid4vp_request",
                        crate::shell::chrome::text_field(&p.oid4vp_request)
                            .full_width()
                            .into_any_element(),
                    ))
                    .child(req_actions)
                    .child(div().text_sm().child(text("xlsx.sd-jwt.step2")));

                if claims.is_empty() {
                    body = body
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(0x666666))
                                .child(text("xlsx.sd-jwt.present-empty")),
                        )
                        .child(
                            h_flex()
                                .gap_2()
                                .flex_wrap()
                                .child(
                                    crate::shell::chrome::action_button("sd-jwt-goto-issue")
                                        .small()
                                        .label(text("xlsx.sd-jwt.tab-issue"))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            if let Some(panel) =
                                                this.wb_mut().panels.sd_jwt.as_mut()
                                            {
                                                panel.active_tab = SdJwtRoleTab::Issue;
                                            }
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    crate::shell::chrome::action_button("sd-jwt-goto-verify")
                                        .small()
                                        .label(text("xlsx.sd-jwt.tab-verify"))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            if let Some(panel) =
                                                this.wb_mut().panels.sd_jwt.as_mut()
                                            {
                                                panel.active_tab = SdJwtRoleTab::Verify;
                                            }
                                            cx.notify();
                                        })),
                                ),
                        );
                } else {
                    // Credential Summary Card
                    let mut badges = h_flex().gap_1().flex_wrap().child(
                        div()
                            .px(px(6.))
                            .py(px(2.))
                            .rounded(px(4.))
                            .bg(rgb(0xE0F2FE))
                            .text_xs()
                            .text_color(rgb(0x0369A1))
                            .child(SharedString::from(card_summary.type_label.clone())),
                    );
                    if card_summary.has_holder_binding_proof {
                        badges = badges.child(
                            div()
                                .px(px(6.))
                                .py(px(2.))
                                .rounded(px(4.))
                                .bg(rgb(0xDCFCE7))
                                .text_xs()
                                .text_color(rgb(0x166534))
                                .child("Passkey 所持証明"),
                        );
                    }
                    if card_summary.has_face_photo {
                        badges = badges.child(
                            div()
                                .px(px(6.))
                                .py(px(2.))
                                .rounded(px(4.))
                                .bg(rgb(0xF3E8FF))
                                .text_xs()
                                .text_color(rgb(0x6B21A8))
                                .child("顔写真あり"),
                        );
                    }
                    let disclosed_str = disclosed_count.to_string();
                    let total_str = total_claims.to_string();
                    let summary_line = tr_format(
                        "xlsx.sd-jwt.disclosed-count",
                        &[("disclosed", &disclosed_str), ("total", &total_str)],
                    );
                    body = body.child(
                        v_flex()
                            .gap_1()
                            .p(px(8.))
                            .rounded(px(6.))
                            .border_1()
                            .border_color(rgb(0xCBD5E1))
                            .bg(rgb(0xF8FAFC))
                            .child(badges)
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(0x475569))
                                    .child(SharedString::from(format!(
                                        "発行者: {} | {}",
                                        if card_summary.issuer.is_empty() {
                                            "-"
                                        } else {
                                            &card_summary.issuer
                                        },
                                        summary_line
                                    ))),
                            )
                            .child(
                                h_flex().gap_2().flex_wrap().child(
                                    crate::shell::chrome::action_button("sd-jwt-minimal-disclose")
                                        .small()
                                        .label("最小限開示 (氏名・生年月日のみ)")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.apply_minimal_disclosure(cx)
                                        })),
                                ),
                            ),
                    );

                    // Hierarchical VC Claim Tree
                    let mut list = v_flex().gap_1();
                    let mut node_counter = 0usize;
                    let mut stack: Vec<(usize, bool, VcTreeNode)> = claim_tree
                        .into_iter()
                        .enumerate()
                        .rev()
                        .map(|(i, n)| (0, i + 1 == total_claims.max(1), n))
                        .collect();
                    // Re-mark last top-level node cleanly
                    if let Some(first) = stack.first_mut() {
                        first.1 = true;
                    }
                    while let Some((depth, is_last, node)) = stack.pop() {
                        let idx = node_counter;
                        node_counter += 1;
                        let has_children = !node.children.is_empty();
                        let is_collapsed = collapsed_paths.contains(&node.path);
                        let branch = if depth == 0 {
                            ""
                        } else if is_last {
                            "└─ "
                        } else {
                            "├─ "
                        };
                        let mut row = h_flex()
                            .gap_1()
                            .items_center()
                            .pl(px((depth * 14) as f32));
                        if !branch.is_empty() {
                            row = row.child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(0x94A3B8))
                                    .child(branch),
                            );
                        }
                        if has_children {
                            let collapse_path = node.path.clone();
                            let icon = if is_collapsed { "+" } else { "-" };
                            row = row.child(
                                crate::shell::chrome::action_button(SharedString::from(format!(
                                    "sd-jwt-tree-fold-{idx}"
                                )))
                                .small()
                                .label(icon)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.toggle_tree_collapse(&collapse_path, cx)
                                })),
                            );
                        }
                        if node.is_sensitive {
                            row = row.child(
                                div()
                                    .px(px(4.))
                                    .py(px(1.))
                                    .rounded(px(3.))
                                    .bg(rgb(0xFEF3C7))
                                    .text_xs()
                                    .text_color(rgb(0x92400E))
                                    .child("機微"),
                            );
                        }
                        let text_line = format!("{}: {}", node.label, node.summary_value);
                        if depth == 0 && node.selective {
                            let toggle_path = node.path.clone();
                            let tag = if node.disclose { "[開示]" } else { "[非開示]" };
                            let btn = crate::shell::chrome::action_button(SharedString::from(
                                format!("sd-jwt-claim-toggle-{idx}"),
                            ))
                            .small()
                            .label(SharedString::from(format!("{tag} {text_line}")))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.toggle_sd_jwt_claim_disclose(&toggle_path, cx);
                            }));
                            row = row.child(if node.disclose { btn.primary() } else { btn });
                        } else {
                            row = row.child(
                                div()
                                    .text_xs()
                                    .text_color(if node.disclose {
                                        rgb(0x334155)
                                    } else {
                                        rgb(0x94A3B8)
                                    })
                                    .child(SharedString::from(text_line)),
                            );
                        }
                        list = list.child(row);

                        if has_children && !is_collapsed {
                            let child_len = node.children.len();
                            for (ci, child) in node.children.into_iter().enumerate().rev() {
                                stack.push((depth + 1, ci + 1 == child_len, child));
                            }
                        }
                    }

                    body = body
                        .child(list)
                        .child(div().text_sm().child(text("xlsx.sd-jwt.step3")))
                        .child(
                            crate::shell::chrome::action_button("sd-jwt-toggle-json-preview")
                                .small()
                                .label(if show_disclosed_json {
                                    "詳細 JSON を隠す"
                                } else {
                                    "詳細 JSON を表示"
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if let Some(panel) = this.wb_mut().panels.sd_jwt.as_mut() {
                                        panel.show_disclosed_json = !panel.show_disclosed_json;
                                    }
                                    cx.notify();
                                })),
                        );
                    if show_disclosed_json {
                        body = body.child(
                            div()
                                .text_xs()
                                .text_color(rgb(0x333333))
                                .child(SharedString::from(disclosed_json_pretty)),
                        );
                    }

                    let pres_copy = presentation_token.clone();
                    body = body.child(
                        h_flex()
                            .gap_2()
                            .flex_wrap()
                            .child(
                                crate::shell::chrome::action_button("sd-jwt-copy-vp-token")
                                    .primary()
                                    .label(text("xlsx.sd-jwt.copy-vp-short"))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.regenerate_sd_jwt(cx);
                                        // Only the token just built for the current request: never an older
                                        // one captured at render time, which may be bound to another verifier.
                                        let token = this
                                            .sheet_state()
                                            .and_then(|s| s.panels.sd_jwt.as_ref())
                                            .and_then(|p| p.kb_output.as_ref())
                                            .map(|k| k.vp_token.clone());
                                        let Some(token) = token else {
                                            if let Some(panel) = this.wb_mut().panels.sd_jwt.as_mut() {
                                                panel.message = MISSING_AUDIENCE_MESSAGE.to_string();
                                                panel.is_error = true;
                                            }
                                            cx.notify();
                                            return;
                                        };
                                        cx.write_to_clipboard(ClipboardItem::new_string(token));
                                        if let Some(panel) = this.wb_mut().panels.sd_jwt.as_mut() {
                                            panel.message = text("xlsx.sd-jwt.copied").to_string();
                                            panel.is_error = false;
                                        }
                                        cx.notify();
                                    })),
                            )
                            .child(
                                crate::shell::chrome::action_button("sd-jwt-copy-presentation")
                                    .small()
                                    .label(text("xlsx.sd-jwt.copy-sd-jwt"))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.regenerate_sd_jwt(cx);
                                        let token = this
                                            .sheet_state()
                                            .and_then(|s| s.panels.sd_jwt.as_ref())
                                            .and_then(|p| p.output.as_ref())
                                            .map(|o| o.sd_jwt_presentation.clone())
                                            .unwrap_or_else(|| pres_copy.clone());
                                        cx.write_to_clipboard(ClipboardItem::new_string(token));
                                        if let Some(panel) = this.wb_mut().panels.sd_jwt.as_mut() {
                                            panel.message = text("xlsx.sd-jwt.copied").to_string();
                                            panel.is_error = false;
                                        }
                                        cx.notify();
                                    })),
                            )
                            .child(
                                crate::shell::chrome::action_button("sd-jwt-copy-mdoc-step3")
                                    .small()
                                    .label("mDOC コピー")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.regenerate_sd_jwt(cx);
                                        let token = this
                                            .sheet_state()
                                            .and_then(|s| s.panels.sd_jwt.as_ref())
                                            .and_then(|p| p.mdoc_output.as_ref())
                                            .map(|m| m.base64url_presentation.clone())
                                            .unwrap_or_default();
                                        cx.write_to_clipboard(ClipboardItem::new_string(token));
                                        if let Some(panel) = this.wb_mut().panels.sd_jwt.as_mut() {
                                            panel.message = text("xlsx.sd-jwt.copied").to_string();
                                            panel.is_error = false;
                                        }
                                        cx.notify();
                                    })),
                            ),
                    );
                }
            }
            SdJwtRoleTab::Issue => {
                let full_copy = full_token.clone();
                let payload_copy = payload_json.clone();

                body = body
                    .child(div().text_sm().child(text("xlsx.sd-jwt.step1")))
                    .child(
                        h_flex()
                            .gap_2()
                            .flex_wrap()
                            .child(
                                crate::shell::chrome::action_button("sd-jwt-template-pid")
                                    .small()
                                    .label(text("xlsx.sd-jwt.template-pid"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.apply_sd_jwt_template(SdJwtTemplateKind::Pid, cx)
                                    })),
                            )
                            .child(
                                crate::shell::chrome::action_button("sd-jwt-template-mdl")
                                    .small()
                                    .label(text("xlsx.sd-jwt.template-mdl"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.apply_sd_jwt_template(
                                            SdJwtTemplateKind::Iso18013Mdl,
                                            cx,
                                        )
                                    })),
                            ),
                    )
                    .child(
                        v_flex()
                            .gap_1()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(0x475569))
                                    .child("本人確認証跡の保存と提示（シートへ項目を展開）"),
                            )
                            .child(
                                h_flex()
                                    .gap_2()
                                    .flex_wrap()
                                    .child(
                                        crate::shell::chrome::action_button(
                                            "sd-jwt-template-mynumber",
                                        )
                                        .small()
                                        .label("マイナンバーカード")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.apply_sd_jwt_template(
                                                SdJwtTemplateKind::MyNumberCard,
                                                cx,
                                            )
                                        })),
                                    )
                                    .child(
                                        crate::shell::chrome::action_button(
                                            "sd-jwt-template-jpdl",
                                        )
                                        .small()
                                        .label("運転免許証")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.apply_sd_jwt_template(
                                                SdJwtTemplateKind::DriversLicense,
                                                cx,
                                            )
                                        })),
                                    )
                                    .child(
                                        crate::shell::chrome::action_button(
                                            "sd-jwt-template-passport",
                                        )
                                        .small()
                                        .label("パスポート")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.apply_sd_jwt_template(
                                                SdJwtTemplateKind::Passport,
                                                cx,
                                            )
                                        })),
                                    ),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(0x64748b))
                                    .child("※ 読み取った本人確認証跡を SD-JWT / mDOC 形式で保存・選択的開示できます。"),
                            ),
                    )
                    .child(div().text_sm().child(text("xlsx.sd-jwt.bind-selection")))
                    .child(mark(
                        "bind_path",
                        crate::shell::chrome::text_field(&p.bind_path)
                            .full_width()
                            .into_any_element(),
                    ))
                    .child(
                        h_flex()
                            .gap_2()
                            .flex_wrap()
                            .child(
                                crate::shell::chrome::action_button("sd-jwt-bind-sd")
                                    .small()
                                    .label(text("xlsx.sd-jwt.bind-sd"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.bind_selection_to_sd_jwt(true, cx)
                                    })),
                            )
                            .child(
                                crate::shell::chrome::action_button("sd-jwt-bind-claim")
                                    .small()
                                    .label(text("xlsx.sd-jwt.bind-claim"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.bind_selection_to_sd_jwt(false, cx)
                                    })),
                            ),
                    )
                    .child(div().text_sm().child(text("xlsx.sd-jwt.iss")))
                    .child(mark(
                        "iss",
                        crate::shell::chrome::text_field(&p.iss)
                            .full_width()
                            .into_any_element(),
                    ))
                    .child(div().text_sm().child(text("xlsx.sd-jwt.vct")))
                    .child(mark(
                        "vct",
                        crate::shell::chrome::text_field(&p.vct)
                            .full_width()
                            .into_any_element(),
                    ))
                    .child(div().text_sm().child(text("xlsx.sd-jwt.issuer-jwk")))
                    .child(mark(
                        "issuer_jwk",
                        crate::shell::chrome::text_field(&p.issuer_jwk)
                            .full_width()
                            .into_any_element(),
                    ))
                    .child(
                        h_flex()
                            .gap_2()
                            .flex_wrap()
                            .child(
                                crate::shell::chrome::action_button("sd-jwt-gen-issuer-key")
                                    .small()
                                    .label("永続発行鍵を生成・保存")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.generate_persistent_issuer_key(cx)
                                    })),
                            )
                            .child(
                                crate::shell::chrome::action_button("sd-jwt-clear-issuer-key")
                                    .small()
                                    .label("発行鍵をクリア")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.clear_persistent_issuer_key(cx)
                                    })),
                            ),
                    )
                    .child(mark(
                        "include_cnf",
                        {
                            let btn = crate::shell::chrome::action_button("sd-jwt-include-cnf")
                                .small()
                                .label(text("xlsx.sd-jwt.include-cnf"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if let Some(panel) = this.wb_mut().panels.sd_jwt.as_mut() {
                                        panel.include_cnf = !panel.include_cnf;
                                    }
                                    this.regenerate_sd_jwt(cx);
                                }));
                            if include_cnf { btn.primary() } else { btn }.into_any_element()
                        },
                    ))
                    .child(
                        h_flex()
                            .gap_2()
                            .flex_wrap()
                            .child(
                                crate::shell::chrome::action_button("sd-jwt-copy-all")
                                    .primary()
                                    .small()
                                    .label(text("xlsx.sd-jwt.copy-all"))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.regenerate_sd_jwt(cx);
                                        let token = this
                                            .sheet_state()
                                            .and_then(|s| s.panels.sd_jwt.as_ref())
                                            .and_then(|p| p.output.as_ref())
                                            .map(|o| o.sd_jwt_all.clone())
                                            .unwrap_or_else(|| full_copy.clone());
                                        cx.write_to_clipboard(ClipboardItem::new_string(token));
                                        if let Some(panel) = this.wb_mut().panels.sd_jwt.as_mut() {
                                            panel.message = text("xlsx.sd-jwt.copied").to_string();
                                            panel.is_error = false;
                                        }
                                        cx.notify();
                                    })),
                            )
                            .child(
                                crate::shell::chrome::action_button("sd-jwt-copy-payload")
                                    .small()
                                    .label(text("xlsx.sd-jwt.copy-payload"))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.regenerate_sd_jwt(cx);
                                        let payload = this
                                            .sheet_state()
                                            .and_then(|s| s.panels.sd_jwt.as_ref())
                                            .and_then(|p| p.output.as_ref())
                                            .map(|o| o.payload_json.clone())
                                            .unwrap_or_else(|| payload_copy.clone());
                                        cx.write_to_clipboard(ClipboardItem::new_string(payload));
                                        if let Some(panel) = this.wb_mut().panels.sd_jwt.as_mut() {
                                            panel.message = text("xlsx.sd-jwt.copied").to_string();
                                            panel.is_error = false;
                                        }
                                        cx.notify();
                                    })),
                            )
                            .child(
                                crate::shell::chrome::action_button("sd-jwt-copy-mdoc-issue")
                                    .small()
                                    .label("mDOC コピー")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.regenerate_sd_jwt(cx);
                                        let token = this
                                            .sheet_state()
                                            .and_then(|s| s.panels.sd_jwt.as_ref())
                                            .and_then(|p| p.mdoc_output.as_ref())
                                            .map(|m| m.base64url_presentation.clone())
                                            .unwrap_or_default();
                                        cx.write_to_clipboard(ClipboardItem::new_string(token));
                                        if let Some(panel) = this.wb_mut().panels.sd_jwt.as_mut() {
                                            panel.message = text("xlsx.sd-jwt.copied").to_string();
                                            panel.is_error = false;
                                        }
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(div().text_sm().child(text("xlsx.sd-jwt.schema-section")))
                    .child(mark(
                        "schema_json",
                        crate::shell::chrome::text_field(&p.schema_json)
                            .full_width()
                            .into_any_element(),
                    ))
                    .child(
                        h_flex()
                            .gap_2()
                            .flex_wrap()
                            .child(
                                crate::shell::chrome::action_button("sd-jwt-infer-schema")
                                    .small()
                                    .label(text("xlsx.sd-jwt.infer-schema"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.infer_sd_jwt_schema(window, cx)
                                    })),
                            )
                            .child(
                                crate::shell::chrome::action_button("sd-jwt-apply-schema")
                                    .small()
                                    .label(text("xlsx.sd-jwt.apply-schema"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.apply_sd_jwt_schema(cx)
                                    })),
                            )
                            .child(
                                crate::shell::chrome::action_button("sd-jwt-copy-schema")
                                    .small()
                                    .label(text("xlsx.sd-jwt.copy-schema"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        let raw = this
                                            .sheet_state()
                                            .and_then(|s| s.panels.sd_jwt.as_ref())
                                            .map(|p| p.schema_json.read(cx).value().to_string())
                                            .unwrap_or_default();
                                        cx.write_to_clipboard(ClipboardItem::new_string(raw));
                                        if let Some(panel) = this.wb_mut().panels.sd_jwt.as_mut() {
                                            panel.message = text("xlsx.sd-jwt.copied").to_string();
                                            panel.is_error = false;
                                        }
                                        cx.notify();
                                    })),
                            ),
                    );
            }
            SdJwtRoleTab::Verify => {
                body = body
                    .child(div().text_sm().child(text("xlsx.sd-jwt.import-input")))
                    .child(mark(
                        "import_token",
                        crate::shell::chrome::text_field(&p.import_token)
                            .full_width()
                            .into_any_element(),
                    ))
                    .child(div().text_sm().child(text("xlsx.sd-jwt.issuer-jwk")))
                    .child(mark(
                        "issuer_jwk",
                        crate::shell::chrome::text_field(&p.issuer_jwk)
                            .full_width()
                            .into_any_element(),
                    ))
                    .child(
                        crate::shell::chrome::action_button("sd-jwt-import-apply")
                            .primary()
                            .small()
                            .label(text("xlsx.sd-jwt.import-apply"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.import_sd_jwt_or_mdoc(cx)
                            })),
                    );

                if let Some(summary) = last_verified {
                    let verified_str = summary.digests_verified.to_string();
                    let total_str = summary.digests_total.to_string();
                    let summary_text = tr_format(
                        "xlsx.sd-jwt.verify-summary",
                        &[
                            ("format", &summary.format),
                            ("vct", &summary.vct_or_doctype),
                            ("issuer", &summary.issuer),
                            ("verified", &verified_str),
                            ("total", &total_str),
                            ("sig", &summary.signature_status),
                        ],
                    );
                    let border_color = if summary.signature_invalid {
                        rgb(0xD9534F)
                    } else {
                        rgb(0x2E7D32)
                    };
                    body = body.child(
                        div()
                            .p(px(8.))
                            .rounded(px(6.))
                            .border_1()
                            .border_color(border_color)
                            .text_xs()
                            .child(SharedString::from(summary_text)),
                    );
                    if !verified_tree.is_empty() {
                        let mut vlist = v_flex().gap_1();
                        let mut vstack: Vec<(usize, bool, VcTreeNode)> = verified_tree
                            .into_iter()
                            .enumerate()
                            .rev()
                            .map(|(i, n)| (0, i == 0, n))
                            .collect();
                        while let Some((depth, is_last, node)) = vstack.pop() {
                            let branch = if depth == 0 {
                                ""
                            } else if is_last {
                                "└─ "
                            } else {
                                "├─ "
                            };
                            let digest_tag = match node.digest_verified {
                                Some(true) => " [OK]",
                                Some(false) => " [NG]",
                                None => "",
                            };
                            vlist = vlist.child(
                                div()
                                    .pl(px((depth * 14) as f32))
                                    .text_xs()
                                    .text_color(rgb(0x334155))
                                    .child(SharedString::from(format!(
                                        "{branch}{}: {}{digest_tag}",
                                        node.label, node.summary_value
                                    ))),
                            );
                            let child_len = node.children.len();
                            for (ci, child) in node.children.into_iter().enumerate().rev() {
                                vstack.push((depth + 1, ci + 1 == child_len, child));
                            }
                        }
                        body = body.child(vlist);
                    }
                }
            }
        }

        // Cross-workflow shortcuts: Form Input Assist (Prefill) & Assistant
        {
            let mut shortcuts = h_flex().gap_2().flex_wrap();
            #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
            {
                shortcuts = shortcuts.child(
                    crate::shell::chrome::action_button("sd-jwt-open-prefill")
                        .small()
                        .label(text("xlsx.sd-jwt.open-prefill"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.wb_mut().panels.sd_jwt = None;
                            this.open_prefill_preview(window, cx);
                        })),
                );
            }
            shortcuts = shortcuts.child(
                crate::shell::chrome::action_button("sd-jwt-open-assistant")
                    .small()
                    .label("Assistant で相談...")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.wb_mut().panels.sd_jwt = None;
                        this.open_ai_assistant_panel(window, cx);
                    })),
            );
            body = body.child(shortcuts);
        }

        if !message.is_empty() {
            let color = if is_error {
                rgb(0xD9534F)
            } else {
                rgb(0x2E7D32)
            };
            body = body.child(
                div()
                    .text_sm()
                    .text_color(color)
                    .child(SharedString::from(message)),
            );
        }

        let actions = crate::shell::chrome::action_bar()
            .action(
                crate::shell::chrome::ActionDefinition::new(
                    "sd-jwt-generate",
                    "",
                    crate::shell::chrome::ActionButtonKind::Primary,
                )
                .label(text("xlsx.sd-jwt.generate"))
                .on_click(cx.listener(|this, _, _, cx| this.regenerate_sd_jwt(cx))),
            )
            .action(crate::shell::chrome::dialog_cancel_definition(cx));

        Some(SidebarPanel::with_footer(
            text("xlsx.sd-jwt.title"),
            body.into_any_element(),
            actions,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::current_unix_timestamp;

    #[test]
    fn current_timestamp_is_after_demo_epoch_on_native() {
        #[cfg(not(target_family = "wasm"))]
        assert!(current_unix_timestamp() > 1_700_000_000);
    }

    #[test]
    fn every_caption_is_in_both_languages() {
        for table in [
            include_str!("../../ibis-office-base/i18n/ja/xlsx.tsv"),
            include_str!("../../ibis-office-base/i18n/en/xlsx.tsv"),
        ] {
            for id in [
                "xlsx.sd-jwt",
                "xlsx.sd-jwt.title",
                "xlsx.sd-jwt.iss",
                "xlsx.sd-jwt.vct",
                "xlsx.sd-jwt.include-cnf",
                "xlsx.sd-jwt.issuer-jwk",
                "xlsx.sd-jwt.claims-summary",
                "xlsx.sd-jwt.no-claims",
                "xlsx.sd-jwt.generate",
                "xlsx.sd-jwt.copy-presentation",
                "xlsx.sd-jwt.copy-all",
                "xlsx.sd-jwt.copy-payload",
                "xlsx.sd-jwt.copied",
                "xlsx.sd-jwt.invalid-jwk",
                "xlsx.sd-jwt.oid4vp-request",
                "xlsx.sd-jwt.apply-oid4vp",
                "xlsx.sd-jwt.copy-vp-token",
                "xlsx.sd-jwt.oid4vp-applied",
                "xlsx.sd-jwt.invalid-oid4vp",
                "xlsx.sd-jwt.templates",
                "xlsx.sd-jwt.template-pid",
                "xlsx.sd-jwt.template-mdl",
                "xlsx.sd-jwt.template-applied",
                "xlsx.sd-jwt.bind-selection",
                "xlsx.sd-jwt.bind-sd",
                "xlsx.sd-jwt.bind-claim",
                "xlsx.sd-jwt.bound-status",
                "xlsx.sd-jwt.bind-error",
                "xlsx.sd-jwt.step1",
                "xlsx.sd-jwt.step2",
                "xlsx.sd-jwt.step3",
                "xlsx.sd-jwt.empty-guide",
                "xlsx.sd-jwt.disclosed-count",
                "xlsx.sd-jwt.disclosed-preview",
                "xlsx.sd-jwt.copy-sd-jwt",
                "xlsx.sd-jwt.advanced-show",
                "xlsx.sd-jwt.advanced-hide",
                "xlsx.sd-jwt.tag-disclose",
                "xlsx.sd-jwt.tag-hidden",
                "xlsx.sd-jwt.tag-fixed",
                "xlsx.sd-jwt.schema-section",
                "xlsx.sd-jwt.infer-schema",
                "xlsx.sd-jwt.apply-schema",
                "xlsx.sd-jwt.copy-schema",
                "xlsx.sd-jwt.schema-inferred",
                "xlsx.sd-jwt.schema-applied",
                "xlsx.sd-jwt.import-toggle",
                "xlsx.sd-jwt.import-hide",
                "xlsx.sd-jwt.import-input",
                "xlsx.sd-jwt.import-apply",
                "xlsx.sd-jwt.import-ok",
                "xlsx.sd-jwt.copy-vp-short",
                "xlsx.sd-jwt.tab-present",
                "xlsx.sd-jwt.tab-issue",
                "xlsx.sd-jwt.tab-verify",
                "xlsx.sd-jwt.sandbox-badge",
                "xlsx.sd-jwt.sandbox-note",
                "xlsx.sd-jwt.present-empty",
                "xlsx.sd-jwt.verify-summary",
                "xlsx.sd-jwt.open-prefill",
            ] {
                assert!(
                    table.lines().any(|l| l.split('\t').next() == Some(id)),
                    "{id} is missing"
                );
            }
        }
    }
}
