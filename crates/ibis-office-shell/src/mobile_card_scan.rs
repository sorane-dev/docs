// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Mobile (Android / iOS) physical IC card NFC scan dialog and hardware-bound `COSE_Encrypt0`
//! mDOC storage / selective-disclosure presentation flow.
//!
//! Security invariants:
//! - Before transmitting any PIN/MRZ over NFC, the card is probed with a public `SELECT DF` by
//!   AID (`verify_expected_card_aid`) so tapping the wrong card never consumes PIN retry counters.
//! - By default (or when no issuer bundle is imported), the card is read into an ephemeral
//!   memory-only preview (`CardEvidencePreview { ephemeral: true }`) and cleared on close.
//! - When saving is enabled, the card evidence is issued as an ISO/IEC 18013-5 `IssuerSigned`
//!   mDOC bound ONLY to the OS hardware public key (`HardwareDeviceKey`: AndroidKeyStore /
//!   iOS Secure Enclave) and stored encrypted at rest as RFC 9052 `COSE_Encrypt0` (`A256GCM`).

#![cfg_attr(not(any(target_os = "ios", target_os = "android", test)), allow(dead_code))]

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use zeroize::Zeroizing;

use crate::card_evidence::{
    CardInput, Issuer, PresentationFormat, PresentationRequest,
};
use crate::i18n::text;
use crate::jpdl_card::AID_JPDL_DF1;
use crate::jpki_card::{AID_CARD_AP, CardTransport, MyNumberPortrait, select_df_response};
use crate::passport_card::AID_EPASSPORT;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MobileCardKind {
    MyNumber,
    Licence,
    Passport,
}

impl MobileCardKind {
    pub(crate) fn title_key(self) -> &'static str {
        match self {
            Self::MyNumber => "card-scan.kind-my-number",
            Self::Licence => "card-scan.kind-licence",
            Self::Passport => "card-scan.kind-passport",
        }
    }

    pub(crate) fn slug(self) -> &'static str {
        match self {
            Self::MyNumber => "mynumber",
            Self::Licence => "jpdl",
            Self::Passport => "mrtd",
        }
    }

    pub(crate) fn aid(self) -> &'static [u8] {
        match self {
            Self::MyNumber => &AID_CARD_AP,
            Self::Licence => &AID_JPDL_DF1,
            Self::Passport => &AID_EPASSPORT,
        }
    }
}

/// Probes the tapped NFC card with a public `SELECT DF` by AID before sending any PIN/MRZ.
/// Returns `Ok(())` only if the card exposes the expected application; returns a user-facing
/// error without touching any credential retry counter if a different or unsupported card is tapped.
pub(crate) fn verify_expected_card_aid(
    transport: &mut dyn CardTransport,
    expected: MobileCardKind,
) -> Result<(), String> {
    if select_df_response(transport, expected.aid())?.is_ok() {
        return Ok(());
    }
    for other in [
        MobileCardKind::MyNumber,
        MobileCardKind::Licence,
        MobileCardKind::Passport,
    ] {
        if other != expected && select_df_response(transport, other.aid())?.is_ok() {
            return Err(text("card-scan.mobile-wrong-card").to_string());
        }
    }
    Err(text("card-scan.unsupported-card").to_string())
}

pub(crate) struct MobileScanValues {
    pub card: MobileCardKind,
    pub values: [Zeroizing<String>; 3],
    pub retain_number: bool,
    pub photo: bool,
    pub photo_with_number: bool,
}

impl MobileScanValues {
    pub(crate) fn validate(&self) -> Result<(), String> {
        let [first, second, third] = &self.values;
        match self.card {
            MobileCardKind::MyNumber => {
                crate::jpki_card::validate_pin4(first)?;
                if self.photo && !self.retain_number && !self.photo_with_number {
                    crate::jpki_card::validate_surface_code_b(second)
                        .map_err(|_| text("card-scan.invalid-surface-code").to_string())?;
                }
            }
            MobileCardKind::Licence => {
                crate::jpki_card::validate_pin4(first)?;
                if !second.is_empty() {
                    crate::jpki_card::validate_pin4(second)?;
                }
            }
            MobileCardKind::Passport => {
                if !(1..=9).contains(&first.len())
                    || !first
                        .bytes()
                        .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'<')
                    || [second, third]
                        .iter()
                        .any(|v| v.len() != 6 || !v.bytes().all(|b| b.is_ascii_digit()))
                {
                    return Err(text("card-scan.invalid-mrz").to_string());
                }
            }
        }
        Ok(())
    }

    pub(crate) fn card_input(&self) -> CardInput<'_> {
        let [first, second, third] = &self.values;
        match self.card {
            MobileCardKind::MyNumber => CardInput::MyNumber {
                pin: first,
                retain_number: self.retain_number,
                portrait: if !self.photo {
                    MyNumberPortrait::None
                } else if self.retain_number || self.photo_with_number {
                    MyNumberPortrait::UseMyNumber
                } else {
                    MyNumberPortrait::CodeB(second)
                },
            },
            MobileCardKind::Licence => CardInput::DriverLicense {
                pin1: first,
                pin2: (!second.is_empty()).then(|| second.as_str()),
            },
            MobileCardKind::Passport => CardInput::Passport {
                number: first,
                birth: second,
                expiry: third,
            },
        }
    }
}

pub(crate) fn card_evidence_dir() -> Result<PathBuf, String> {
    let base = crate::app_data::base()
        .ok_or_else(|| "Could not determine application data directory".to_string())?;
    Ok(base.join("ibisOffice").join("card-evidence"))
}

pub(crate) fn issuer_bundle_path() -> Result<PathBuf, String> {
    Ok(card_evidence_dir()?.join("issuer-bundle.json"))
}

pub(crate) fn load_installed_issuer_bundle() -> Result<Option<Issuer>, String> {
    let path = issuer_bundle_path()?;
    if !path.exists() {
        return Ok(None);
    }
    let json = Zeroizing::new(
        std::fs::read_to_string(&path)
            .map_err(|e| format!("Could not read issuer bundle: {e}"))?,
    );
    Issuer::from_bundle_json(&json).map(Some)
}

fn write_atomic_private(dest: &Path, bytes: &[u8], overwrite: bool) -> Result<(), String> {
    use std::io::Write as _;
    let parent = dest
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    if !overwrite && dest.exists() {
        return Err(format!("Destination already exists: {}", dest.display()));
    }
    let mut rnd = [0u8; 8];
    getrandom::fill(&mut rnd).map_err(|_| "OS random generator unavailable".to_string())?;
    let mut suffix = String::with_capacity(16);
    for b in rnd {
        suffix.push_str(&format!("{b:02x}"));
    }
    let tmp_path = parent.join(format!(".tmp-sorane-{suffix}"));
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.mode(0o600);
    }
    let write_res = (|| -> Result<(), String> {
        let mut file = opts.open(&tmp_path).map_err(|e| e.to_string())?;
        file.write_all(bytes).map_err(|e| e.to_string())?;
        file.sync_all().map_err(|e| e.to_string())?;
        Ok(())
    })();
    if let Err(err) = write_res {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(err);
    }
    if !overwrite {
        // Prefer hard_link + remove_file on Unix to avoid clobbering concurrent files.
        match std::fs::hard_link(&tmp_path, dest) {
            Ok(()) => {
                let _ = std::fs::remove_file(&tmp_path);
                return Ok(());
            }
            Err(_) if dest.exists() => {
                let _ = std::fs::remove_file(&tmp_path);
                return Err(format!("Destination already exists: {}", dest.display()));
            }
            Err(_) => {
                // Filesystems without hard_link support (e.g. some Android FUSE dirs): fall back to rename.
            }
        }
    }
    if let Err(err) = std::fs::rename(&tmp_path, dest) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(err.to_string());
    }
    Ok(())
}

pub(crate) fn install_issuer_bundle_from_file(source: &Path) -> Result<Issuer, String> {
    let json = Zeroizing::new(
        std::fs::read_to_string(source)
            .map_err(|e| format!("Could not read selected issuer bundle: {e}"))?,
    );
    let issuer = Issuer::from_bundle_json(&json)?;
    let dest = issuer_bundle_path()?;
    write_atomic_private(&dest, json.as_bytes(), true)?;
    Ok(issuer)
}

pub(crate) fn new_cose_mdoc_path(kind: MobileCardKind) -> Result<PathBuf, String> {
    let dir = card_evidence_dir()?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let ts = time::OffsetDateTime::now_utc().unix_timestamp();
    let mut candidate = dir.join(format!("{}-{ts}.mdoc.cose", kind.slug()));
    let mut suffix = 1u32;
    while candidate.exists() {
        candidate = dir.join(format!("{}-{ts}-{suffix}.mdoc.cose", kind.slug()));
        suffix += 1;
    }
    Ok(candidate)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct MobilePresentationRequest {
    format: String,
    credential_id: String,
    pub(crate) client_id: String,
    nonce: String,
    pub(crate) response_uri: String,
    pub(crate) claims: BTreeSet<String>,
    pub(crate) number_purpose: Option<String>,
}

impl MobilePresentationRequest {
    pub(crate) fn load(path: &Path) -> Result<Self, String> {
        let bytes = std::fs::read(path)
            .map_err(|e| format!("Could not read presentation request: {e}"))?;
        if bytes.len() > 65536 {
            return Err("Presentation request exceeds size limit".into());
        }
        serde_json::from_slice(&bytes)
            .map_err(|e| format!("Invalid presentation request JSON: {e}"))
    }

    pub(crate) fn presentation(&self) -> Result<PresentationRequest<'_>, String> {
        let format = match self.format.as_str() {
            "mdoc" => PresentationFormat::Mdoc,
            "sd_jwt" => PresentationFormat::SdJwt,
            other => return Err(format!("Unsupported presentation format: {other}")),
        };
        Ok(PresentationRequest {
            format,
            credential_id: &self.credential_id,
            client_id: &self.client_id,
            nonce: &self.nonce,
            response_uri: &self.response_uri,
            claims: &self.claims,
            number_purpose: self.number_purpose.as_deref(),
        })
    }

    pub(crate) fn validate_sensitive_recipient(&self) -> Result<(), String> {
        if !self.claims.contains("my_number") {
            return Ok(());
        }
        let path = card_evidence_dir()?.join("trusted-verifiers.json");
        self.validate_trusted_recipient(&path)
    }

    fn validate_trusted_recipient(&self, path: &Path) -> Result<(), String> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct TrustedVerifier {
            client_id: String,
            response_uri: String,
        }

        let untrusted = || text("card-presentation.untrusted").to_string();
        let bytes = std::fs::read(path).map_err(|_| untrusted())?;
        let verifiers: Vec<TrustedVerifier> =
            serde_json::from_slice(&bytes).map_err(|_| untrusted())?;
        if !verifiers
            .iter()
            .any(|v| v.client_id == self.client_id && v.response_uri == self.response_uri)
        {
            return Err(untrusted());
        }
        Ok(())
    }

    pub(crate) fn review_message(&self) -> Result<String, String> {
        let req = self.presentation()?;
        req.validate_number_purpose()?;
        let safe = |value: &str, maximum: usize| {
            !value.trim().is_empty()
                && value.len() <= maximum
                && !value.chars().any(|ch| {
                    ch.is_control()
                        || matches!(
                            ch,
                            '\u{061c}' | '\u{200e}' | '\u{200f}'
                                | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
                        )
                })
        };
        let purpose = self
            .claims
            .contains("my_number")
            .then(|| self.number_purpose.as_deref().unwrap_or("").trim());
        let endpoint = url::Url::parse(&self.response_uri)
            .ok()
            .filter(|url| {
                url.scheme() == "https"
                    && url.host().is_some()
                    && url.username().is_empty()
                    && url.password().is_none()
                    && url.fragment().is_none()
            })
            .ok_or_else(|| text("card-presentation.invalid").to_string())?;
        let claims = self
            .claims
            .iter()
            .map(|c| format!("{c:?}"))
            .collect::<Vec<_>>()
            .join(", ");
        if !safe(&self.response_uri, 300)
            || !safe(endpoint.as_str(), 300)
            || !safe(&self.client_id, 200)
            || self.claims.iter().any(|v| !safe(v, 100))
            || !safe(&claims, 500)
            || purpose.is_some_and(|v| !safe(v, 200))
        {
            return Err(text("card-presentation.invalid").to_string());
        }
        let mut message = format!(
            "{}  {}\n{}  {}\n\n{}\n{}\n{}",
            text("card-presentation.verifier"),
            self.client_id,
            text("card-presentation.endpoint"),
            endpoint,
            text("card-presentation.claims"),
            claims,
            text("card-presentation.metadata"),
        );
        if let Some(purpose) = purpose {
            message.push_str(&format!(
                "\n\n{}\n{purpose}",
                text("card-presentation.number")
            ));
        }
        message.push_str(&format!(
            "\n\n{}  {}\n{}",
            text("card-presentation.format"),
            self.format,
            text("card-presentation.cleartext-output"),
        ));
        Ok(message)
    }
}

#[cfg(any(target_os = "android", target_os = "ios"))]
mod mobile_ui {
    use gpui_kit::component::Disableable as _;
    use gpui_kit::component::button::ButtonVariants as _;
    use gpui_kit::component::input::InputState;
    use gpui_kit::*;
    use sorane_vc::sd_jwt_mdoc::DeviceKeySigner as _;
    use zeroize::Zeroizing;

    use super::*;
    use crate::card_evidence;
    use crate::chrome::{ActionButtonKind, ActionDefinition, SidebarPanel};
    use crate::cose_mdoc_store::{
        DEFAULT_STORAGE_KEY_ALIAS, HardwareDeviceKey, load_hardware_storage_key,
    };
    use crate::editor::BaseEditor;
    use crate::structured_code_view::StructuredCodeView;

    fn mobile_nfc_available() -> bool {
        #[cfg(target_os = "android")]
        {
            crate::jpki_card::mobile_nfc::AndroidNfcCardTransport::is_available()
        }
        #[cfg(target_os = "ios")]
        {
            crate::jpki_card::mobile_nfc::IosNfcCardTransport::is_available()
        }
    }

    pub(crate) struct MobileCardScanDialog {
        card: MobileCardKind,
        secrets: [Entity<InputState>; 3],
        retain_number: bool,
        photo: bool,
        photo_with_number: bool,
        save_cose_mdoc: bool,
        issuer_ready: bool,
        nfc_available: bool,
        error: Option<String>,
    }

    impl BaseEditor {
        pub(crate) fn open_mobile_card_scan(&mut self, window: &mut Window, cx: &mut Context<Self>) {
            if self.mobile_card_scan_running {
                return;
            }
            if self.mobile_card_scan.is_some() {
                self.sidebar_open = true;
                cx.notify();
                return;
            }
            self.end_text_edit(window, cx);
            if self.dialog.active {
                self.close_dialog(window, cx);
            }
            let issuer_ready = issuer_bundle_path().is_ok_and(|p| p.exists());
            self.mobile_card_scan = Some(MobileCardScanDialog {
                card: MobileCardKind::MyNumber,
                secrets: std::array::from_fn(|_| {
                    cx.new(|cx| InputState::new(window, cx).masked(true))
                }),
                retain_number: false,
                photo: false,
                photo_with_number: false,
                save_cose_mdoc: issuer_ready,
                issuer_ready,
                nfc_available: mobile_nfc_available(),
                error: None,
            });
            self.sidebar_open = true;
            cx.notify();
        }

        pub(crate) fn mobile_card_scan_panel(&self, cx: &mut Context<Self>) -> Option<SidebarPanel> {
            let state = self.mobile_card_scan.as_ref()?;
            let mut body = crate::chrome::panel_form();
            if !state.nfc_available {
                body = body.child(crate::chrome::panel_note(text(
                    "card-scan.mobile-nfc-unavailable",
                )));
            } else {
                body = body
                    .child(div().text_sm().child(text("card-scan.mobile-card-type")))
                    .child(
                        gpui_kit::component::h_flex()
                            .gap_1()
                            .flex_wrap()
                            .children([
                                MobileCardKind::MyNumber,
                                MobileCardKind::Licence,
                                MobileCardKind::Passport,
                            ]
                            .into_iter()
                            .map(|kind| {
                                let selected = state.card == kind;
                                let mut btn = crate::chrome::action_button(match kind {
                                    MobileCardKind::MyNumber => "mobile-card-kind-mynumber",
                                    MobileCardKind::Licence => "mobile-card-kind-licence",
                                    MobileCardKind::Passport => "mobile-card-kind-passport",
                                })
                                .label(text(kind.title_key()))
                                .disabled(self.mobile_card_scan_running);
                                if selected {
                                    btn = btn.primary();
                                } else {
                                    btn = btn.ghost();
                                }
                                btn.on_click(cx.listener(move |editor, _, window, cx| {
                                    if let Some(s) = editor.mobile_card_scan.as_mut() {
                                        if s.card != kind {
                                            s.card = kind;
                                            s.secrets = std::array::from_fn(|_| {
                                                cx.new(|cx| {
                                                    InputState::new(window, cx).masked(true)
                                                })
                                            });
                                            s.retain_number = false;
                                            s.photo = false;
                                            s.photo_with_number = false;
                                            s.error = None;
                                            cx.notify();
                                        }
                                    }
                                }))
                            })),
                    );

                let labels: &[&str] = match state.card {
                    MobileCardKind::MyNumber => &["card-scan.my-number-pin"],
                    MobileCardKind::Licence => {
                        &["card-scan.licence-pin1", "card-scan.licence-pin2"]
                    }
                    MobileCardKind::Passport => &[
                        "card-scan.passport-number",
                        "card-scan.passport-birth",
                        "card-scan.passport-expiry",
                    ],
                };
                for (label, field) in labels.iter().zip(&state.secrets) {
                    body = body.child(div().text_sm().child(text(*label))).child(
                        crate::chrome::transient_text_field(field)
                            .full_width()
                            .disabled(self.mobile_card_scan_running),
                    );
                }

                if state.card == MobileCardKind::MyNumber {
                    body = body
                        .child(crate::chrome::checkbox_button(
                            "mobile-card-scan-photo",
                            text("card-scan.include-photo"),
                            state.photo,
                            self.mobile_card_scan_running,
                            cx.listener(|editor, _, _, cx| {
                                if let Some(s) = editor.mobile_card_scan.as_mut() {
                                    s.photo = !s.photo;
                                    cx.notify();
                                }
                            }),
                        ))
                        .child(crate::chrome::checkbox_button(
                            "mobile-card-scan-retain-number",
                            text("card-scan.retain-number"),
                            state.retain_number,
                            self.mobile_card_scan_running,
                            cx.listener(|editor, _, _, cx| {
                                if let Some(s) = editor.mobile_card_scan.as_mut() {
                                    s.retain_number = !s.retain_number;
                                    cx.notify();
                                }
                            }),
                        ))
                        .children((state.photo && !state.retain_number).then(|| {
                            crate::chrome::checkbox_button(
                                "mobile-card-scan-photo-use-number",
                                text("card-scan.photo-use-number"),
                                state.photo_with_number,
                                self.mobile_card_scan_running,
                                cx.listener(|editor, _, _, cx| {
                                    if let Some(s) = editor.mobile_card_scan.as_mut() {
                                        s.photo_with_number = !s.photo_with_number;
                                        cx.notify();
                                    }
                                }),
                            )
                            .ml_4()
                        }))
                        .children(
                            (state.photo && !state.retain_number && !state.photo_with_number).then(
                                || {
                                    crate::chrome::panel_form()
                                        .child(div().text_sm().child(text("card-scan.surface-code")))
                                        .child(
                                            crate::chrome::transient_text_field(&state.secrets[1])
                                                .full_width()
                                                .disabled(self.mobile_card_scan_running),
                                        )
                                        .child(crate::chrome::panel_note(text(
                                            "card-scan.surface-code-help",
                                        )))
                                },
                            ),
                        );
                }

                body = body
                    .child(crate::chrome::checkbox_button(
                        "mobile-card-scan-save-cose",
                        text("card-scan.mobile-save-cose"),
                        state.save_cose_mdoc,
                        self.mobile_card_scan_running,
                        cx.listener(|editor, _, _, cx| {
                            if let Some(s) = editor.mobile_card_scan.as_mut() {
                                s.save_cose_mdoc = !s.save_cose_mdoc;
                                s.error = None;
                                cx.notify();
                            }
                        }),
                    ))
                    .children(state.save_cose_mdoc.then(|| {
                        gpui_kit::component::v_flex()
                            .gap_1()
                            .pl_4()
                            .child(
                                crate::chrome::action_button("mobile-card-import-issuer")
                                    .label(text("card-scan.mobile-import-issuer"))
                                    .disabled(self.mobile_card_scan_running)
                                    .on_click(cx.listener(|editor, _, window, cx| {
                                        editor.import_mobile_issuer_bundle(window, cx);
                                    })),
                            )
                            .child(crate::chrome::panel_note(text(if state.issuer_ready {
                                "card-scan.mobile-issuer-ready"
                            } else {
                                "card-scan.mobile-issuer-missing"
                            })))
                    }))
                    .child(crate::chrome::panel_note(text(
                        "card-scan.mobile-hold-prompt",
                    )));
            }

            body = body.children(crate::chrome::panel_message(
                state.error.as_deref().unwrap_or(""),
            ));

            let mut actions = crate::chrome::action_bar();
            if state.nfc_available {
                actions = actions.action(
                    ActionDefinition::new(
                        "mobile-card-scan-start",
                        text(if self.mobile_card_scan_running {
                            "card-scan.working"
                        } else {
                            "card-scan.mobile-scan-action"
                        }),
                        ActionButtonKind::Primary,
                    )
                    .disabled(self.mobile_card_scan_running)
                    .on_click(cx.listener(|editor, _, window, cx| {
                        editor.run_mobile_card_scan(window, cx);
                    })),
                );
            }

            Some(SidebarPanel::with_footer(
                text("card-scan.title"),
                body.into_any_element(),
                actions.action(crate::chrome::dialog_cancel_definition(cx)),
            ))
        }

        fn import_mobile_issuer_bundle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
            let picked = cx.prompt_for_paths(PathPromptOptions {
                files: true,
                directories: false,
                filters: crate::open_filters::extensions_filters(
                    "file.open-filter.subset.json",
                    &[ibis_formats::document_types::EXT_JSON],
                ),
                multiple: false,
                prompt: Some(text("card-scan.mobile-import-issuer").into()),
            });
            cx.spawn_in(window, async move |this, cx| {
                let Ok(Ok(Some(paths))) = picked.await else {
                    return;
                };
                let Some(path) = paths.into_iter().next() else {
                    return;
                };
                let res = cx
                    .background_executor()
                    .spawn(async move { install_issuer_bundle_from_file(&path) })
                    .await;
                let _ = this.update(cx, |editor, cx| {
                    if let Some(s) = editor.mobile_card_scan.as_mut() {
                        match res {
                            Ok(_) => {
                                s.issuer_ready = true;
                                s.error = None;
                            }
                            Err(e) => s.error = Some(e),
                        }
                        cx.notify();
                    }
                });
            })
            .detach();
        }

        fn run_mobile_card_scan(&mut self, window: &mut Window, cx: &mut Context<Self>) {
            if self.mobile_card_scan_running {
                return;
            }
            let Some(state) = self.mobile_card_scan.as_mut() else {
                return;
            };
            let input = MobileScanValues {
                card: state.card,
                values: state
                    .secrets
                    .each_ref()
                    .map(|f| Zeroizing::new(f.read(cx).value().to_string())),
                retain_number: state.retain_number,
                photo: state.photo,
                photo_with_number: state.photo_with_number,
            };
            if let Err(err) = input.validate() {
                state.error = Some(err);
                cx.notify();
                return;
            }
            let save_cose = state.save_cose_mdoc;
            if save_cose && !state.issuer_ready {
                state.error = Some(text("card-scan.mobile-issuer-missing").to_string());
                cx.notify();
                return;
            }
            // Clear PIN/MRZ inputs immediately from UI state.
            state.secrets =
                std::array::from_fn(|_| cx.new(|cx| InputState::new(window, cx).masked(true)));
            state.error = None;
            self.mobile_card_scan_running = true;
            cx.notify();

            let closed = self.closed;
            let card_kind = input.card;
            cx.spawn_in(window, async move |this, cx| {
                let outcome = cx
                    .background_executor()
                    .spawn(async move {
                        let issuer = if save_cose {
                            Some(
                                load_installed_issuer_bundle()?
                                    .ok_or_else(|| text("card-scan.mobile-issuer-missing").to_string())?,
                            )
                        } else {
                            None
                        };

                        #[cfg(target_os = "android")]
                        let mut transport =
                            crate::jpki_card::mobile_nfc::AndroidNfcCardTransport::connect(60_000)?;
                        #[cfg(target_os = "ios")]
                        let mut transport =
                            crate::jpki_card::mobile_nfc::IosNfcCardTransport::connect(Some(
                                "ICカードをiPhoneの上部に近づけてください",
                            ))?;

                        let aid_result = verify_expected_card_aid(&mut transport, input.card);
                        if let Err(err) = aid_result {
                            #[cfg(target_os = "ios")]
                            transport.set_close_error(err.clone());
                            return Err(err);
                        }

                        if let Some(issuer) = issuer {
                            let hw_signer = HardwareDeviceKey::default_device_key();
                            let holder_pub = hw_signer.public_key()?;
                            let storage_key = load_hardware_storage_key(DEFAULT_STORAGE_KEY_ALIAS)?;
                            let (cose_bytes, preview) = card_evidence::capture_cose_mdoc(
                                &mut transport,
                                input.card_input(),
                                &issuer,
                                &holder_pub,
                                &storage_key,
                                DEFAULT_STORAGE_KEY_ALIAS.as_bytes(),
                            )?;
                            let path = new_cose_mdoc_path(input.card)?;
                            write_atomic_private(&path, &cose_bytes, false)?;
                            let loaded = crate::read_file::load_card_preview(preview)?;
                            Ok::<_, String>((Some(path), loaded))
                        } else {
                            let preview = card_evidence::preview_from_card_read(
                                &mut transport,
                                input.card_input(),
                            )?;
                            let loaded = crate::read_file::load_card_preview(preview)?;
                            Ok::<_, String>((None, loaded))
                        }
                    })
                    .await;

                let _ = this.update_in(cx, |editor, window, cx| {
                    editor.mobile_card_scan_running = false;
                    if editor.closed == closed && editor.mobile_card_scan.is_some() {
                        match outcome {
                            Ok((saved_path, loaded)) => {
                                editor.close_dialog(window, cx);
                                let title: SharedString = saved_path
                                    .as_ref()
                                    .and_then(|p| p.file_name())
                                    .map(|n| n.to_string_lossy().into_owned().into())
                                    .unwrap_or_else(|| text(card_kind.title_key()));
                                if let Some(evidence) = loaded.card_evidence {
                                    match StructuredCodeView::for_card(
                                        title.clone(),
                                        evidence,
                                        saved_path.clone(),
                                        window,
                                        cx,
                                    ) {
                                        Ok(view) => {
                                            editor.load(loaded.presentation, title, window, cx);
                                            editor.structured_preview = true;
                                            editor.document.set_read_only(true);
                                            editor.structured_code_view = Some(view);
                                            editor.structured_source = None;
                                            editor.sidebar_open = false;
                                            editor.set_file_path(saved_path.clone());
                                            if let Some(p) = saved_path {
                                                editor.record_recent_file(&p);
                                            }
                                            cx.notify();
                                        }
                                        Err(e) => {
                                            editor.show_alert(
                                                text("shell.open-failed.title"),
                                                e.into(),
                                                cx,
                                            );
                                        }
                                    }
                                }
                            }
                            Err(err) => {
                                if let Some(s) = editor.mobile_card_scan.as_mut() {
                                    s.error = Some(err);
                                }
                            }
                        }
                    }
                    cx.notify();
                });
            })
            .detach();
        }
    }

    pub(crate) fn present_mobile_cose_mdoc(
        cose_path: PathBuf,
        window: &mut Window,
        cx: &mut Context<StructuredCodeView>,
    ) {
        let selected_request = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            filters: crate::open_filters::extensions_filters(
                "file.open-filter.subset.json",
                &[ibis_formats::document_types::EXT_JSON],
            ),
            multiple: false,
            prompt: Some(text("card-presentation.request").into()),
        });
        cx.spawn_in(window, async move |view, cx| {
            let outcome = async {
                let Some(request_path) = selected_request
                    .await
                    .map_err(|_| "Could not select the presentation request")?
                    .map_err(|e| e.to_string())?
                    .and_then(|paths| paths.into_iter().next())
                else {
                    return Ok::<_, String>(None);
                };
                let (request, message, cose_bytes) = cx
                    .background_executor()
                    .spawn(async move {
                        let request = MobilePresentationRequest::load(&request_path)?;
                        request.validate_sensitive_recipient()?;
                        let message = request.review_message()?;
                        let cose_bytes = crate::read_file::read_card_evidence_bytes(&cose_path)?;
                        Ok::<_, String>((request, message, cose_bytes))
                    })
                    .await?;
                let buttons = [
                    PromptButton::ok(text("card-presentation.action")),
                    PromptButton::cancel(text("_shell.cancel")),
                ];
                let Ok(confirmation) = view.update_in(cx, |_, window, cx| {
                    window.prompt(
                        PromptLevel::Warning,
                        &text("card-presentation.confirm"),
                        Some(&message),
                        &buttons,
                        cx,
                    )
                }) else {
                    return Ok(None);
                };
                if confirmation.await.ok() != Some(0) {
                    return Ok(None);
                }
                let vp = cx
                    .background_executor()
                    .spawn(async move {
                        request.validate_sensitive_recipient()?;
                        let storage_key = load_hardware_storage_key(DEFAULT_STORAGE_KEY_ALIAS)?;
                        let hw_signer = HardwareDeviceKey::default_device_key();
                        let pres = request.presentation()?;
                        let vp_json = card_evidence::present_cose_mdoc(
                            &cose_bytes,
                            &storage_key,
                            &pres,
                            &hw_signer,
                        )?;
                        Ok::<_, String>(Zeroizing::new(vp_json))
                    })
                    .await?;
                Ok(Some(vp))
            }
            .await;

            let _ = view.update_in(cx, |view, window, cx| {
                view.finish_card_presentation(cx);
                match outcome {
                    Ok(Some(vp)) => {
                        cx.write_to_clipboard(ClipboardItem::new_string(vp.to_string()));
                        let _ = window.prompt(
                            PromptLevel::Info,
                            &text("card-presentation.saved"),
                            Some(&text("card-presentation.mobile-copied")),
                            &[PromptButton::ok("OK")],
                            cx,
                        );
                    }
                    Ok(None) => {}
                    Err(error) => {
                        let _ = window.prompt(
                            PromptLevel::Warning,
                            &text("card-presentation.failed"),
                            Some(&error),
                            &[PromptButton::ok("OK")],
                            cx,
                        );
                    }
                }
            });
        })
        .detach();
    }
}

#[cfg(any(target_os = "android", target_os = "ios"))]
pub(crate) use mobile_ui::{MobileCardScanDialog, present_mobile_cose_mdoc};

#[cfg(test)]
mod tests {
    use super::*;

    struct MockAidCard {
        aid: Option<&'static [u8]>,
        commands: usize,
    }

    impl CardTransport for MockAidCard {
        fn transmit(&mut self, apdu: &[u8]) -> Result<Vec<u8>, String> {
            let [0x00, 0xA4, 0x04, 0x0C, len, aid @ ..] = apdu else {
                panic!("pre-PIN probe must only send SELECT DF by AID");
            };
            assert_eq!(usize::from(*len), aid.len());
            self.commands += 1;
            Ok(if self.aid == Some(aid) {
                vec![0x90, 0x00]
            } else {
                vec![0x6A, 0x82]
            })
        }
    }

    #[test]
    fn verify_expected_card_aid_rejects_wrong_card_before_pin() {
        let mut myna = MockAidCard {
            aid: Some(&AID_CARD_AP),
            commands: 0,
        };
        assert!(verify_expected_card_aid(&mut myna, MobileCardKind::MyNumber).is_ok());
        assert_eq!(myna.commands, 1);

        let mut licence = MockAidCard {
            aid: Some(&AID_JPDL_DF1),
            commands: 0,
        };
        assert!(verify_expected_card_aid(&mut licence, MobileCardKind::MyNumber).is_err());

        let mut unknown = MockAidCard {
            aid: None,
            commands: 0,
        };
        assert!(verify_expected_card_aid(&mut unknown, MobileCardKind::Passport).is_err());
    }

    #[test]
    fn mobile_scan_values_validation_checks_pin_surface_code_and_mrz() {
        let ok_myna = MobileScanValues {
            card: MobileCardKind::MyNumber,
            values: [
                Zeroizing::new("1234".into()),
                Zeroizing::new(String::new()),
                Zeroizing::new(String::new()),
            ],
            retain_number: false,
            photo: false,
            photo_with_number: false,
        };
        assert!(ok_myna.validate().is_ok());

        let bad_photo_no_code_b = MobileScanValues {
            card: MobileCardKind::MyNumber,
            values: [
                Zeroizing::new("1234".into()),
                Zeroizing::new("123".into()),
                Zeroizing::new(String::new()),
            ],
            retain_number: false,
            photo: true,
            photo_with_number: false,
        };
        assert!(bad_photo_no_code_b.validate().is_err());

        let ok_passport = MobileScanValues {
            card: MobileCardKind::Passport,
            values: [
                Zeroizing::new("TK1234567".into()),
                Zeroizing::new("900101".into()),
                Zeroizing::new("300101".into()),
            ],
            retain_number: false,
            photo: false,
            photo_with_number: false,
        };
        assert!(ok_passport.validate().is_ok());
    }

    #[test]
    fn mobile_presentation_request_enforces_https_and_number_purpose() {
        let req = MobilePresentationRequest {
            format: "mdoc".into(),
            credential_id: "id_myna".into(),
            client_id: "x509_san_dns:verifier.example".into(),
            nonce: "n-123".into(),
            response_uri: "https://verifier.example/cb".into(),
            claims: BTreeSet::from(["name".into(), "my_number".into()]),
            number_purpose: None,
        };
        assert!(req.review_message().is_err());

        let req_with_purpose = MobilePresentationRequest {
            number_purpose: Some("給与所得の源泉徴収票作成事務".into()),
            ..req
        };
        let review = req_with_purpose.review_message().unwrap();
        assert!(review.contains("verifier.example"));
        assert!(review.contains("給与所得の源泉徴収票作成事務"));
    }
}
