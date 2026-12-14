// SPDX-License-Identifier: AGPL-3.0-only

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui_kit::component::Disableable as _;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::input::InputState;
use gpui_kit::*;
use zeroize::Zeroizing;

use crate::card_evidence::{self, CardInput};
use crate::card_wallet_location;
use crate::chrome::{ActionButtonKind, ActionDefinition, SidebarPanel};
use crate::cose_mdoc_store::{
    DEFAULT_STORAGE_KEY_ALIAS, HardwareDeviceKey, load_hardware_storage_key,
};
use crate::editor::BaseEditor;
use crate::i18n::text;
use crate::jpki_card::pcsc_native::PcscCardTransport;
use crate::jpki_card::{AID_CARD_AP, CardTransport, MyNumberPortrait, select_df_response};
use sorane_vc::sd_jwt_mdoc::DeviceKeySigner as _;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Card {
    MyNumber,
    Licence,
    Passport,
}

impl Card {
    fn title(self) -> &'static str {
        match self {
            Self::MyNumber => "card-scan.kind-my-number",
            Self::Licence => "card-scan.kind-licence",
            Self::Passport => "card-scan.kind-passport",
        }
    }

    fn detect(transport: &mut dyn CardTransport) -> Result<Option<Self>, String> {
        // SELECT is public and does not try any credential, even on a locked card.
        use crate::{jpdl_card::AID_JPDL_DF1, passport_card::AID_EPASSPORT};
        let card_applications: [(Self, &[u8]); 3] = [
            (Self::MyNumber, &AID_CARD_AP),
            (Self::Licence, &AID_JPDL_DF1),
            (Self::Passport, &AID_EPASSPORT),
        ];
        for (kind, aid) in card_applications {
            if select_df_response(transport, aid)?.is_ok() {
                return Ok(Some(kind));
            }
        }
        Ok(None)
    }
}

enum ConnectedTransport {
    Pcsc(PcscCardTransport),
    #[cfg(feature = "scenarios")]
    Fixture(crate::card_evidence::fixture::MyNumberFixture),
}

impl ConnectedTransport {
    fn is_present(&self) -> bool {
        match self {
            Self::Pcsc(card) => card.is_present(),
            #[cfg(feature = "scenarios")]
            Self::Fixture(_) => true,
        }
    }
}

impl CardTransport for ConnectedTransport {
    fn transmit(&mut self, apdu: &[u8]) -> Result<Vec<u8>, String> {
        match self {
            Self::Pcsc(card) => card.transmit(apdu),
            #[cfg(feature = "scenarios")]
            Self::Fixture(card) => card.transmit(apdu),
        }
    }
}

type CardSession = Arc<Mutex<Option<ConnectedTransport>>>;

enum ReaderState {
    Checking,
    NoReaders,
    Waiting,
    Unsupported,
    Multiple,
    Error(String),
    Ready(Card, CardSession),
}

impl ReaderState {
    fn label(&self) -> SharedString {
        match self {
            Self::Checking => text("card-scan.checking-readers"),
            Self::NoReaders => text("card-scan.no-readers"),
            Self::Waiting => text("card-scan.card-prompt"),
            Self::Unsupported => text("card-scan.unsupported-card"),
            Self::Multiple => text("card-scan.multiple-cards"),
            Self::Error(error) => error.clone().into(),
            Self::Ready(card, _) => text(card.title()),
        }
    }
}

impl PartialEq for ReaderState {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Ready(left_card, left), Self::Ready(right_card, right)) => {
                left_card == right_card && Arc::ptr_eq(left, right)
            }
            (Self::Error(left), Self::Error(right)) => left == right,
            _ => std::mem::discriminant(self) == std::mem::discriminant(other),
        }
    }
}

struct ConnectedCard {
    reader_name: String,
    kind: Option<Card>,
    session: CardSession,
}

#[derive(Default)]
struct CardMonitor {
    cards: Vec<ConnectedCard>,
}

impl CardMonitor {
    fn poll(&mut self) -> ReaderState {
        let readers = match PcscCardTransport::list_readers() {
            Ok(readers) => readers,
            Err(error) => {
                self.cards.clear();
                return ReaderState::Error(error);
            }
        };
        self.cards.retain(|card| {
            readers.contains(&card.reader_name)
                && card.session.lock().is_ok_and(|session| {
                    session.as_ref().is_some_and(ConnectedTransport::is_present)
                })
        });
        if readers.is_empty() {
            return ReaderState::NoReaders;
        }
        let mut last_error = None;
        for reader_name in readers {
            if self
                .cards
                .iter()
                .any(|card| card.reader_name == reader_name)
            {
                continue;
            }
            let mut transport = match PcscCardTransport::connect_if_present(&reader_name) {
                Ok(Some(transport)) => transport,
                Ok(None) => continue,
                Err(error) => {
                    last_error = Some(error);
                    continue;
                }
            };
            match Card::detect(&mut transport) {
                Ok(kind) => self.cards.push(ConnectedCard {
                    reader_name,
                    kind,
                    session: Arc::new(Mutex::new(Some(ConnectedTransport::Pcsc(transport)))),
                }),
                Err(error) => last_error = Some(error),
            }
        }
        let mut supported = self
            .cards
            .iter()
            .filter_map(|card| card.kind.map(|kind| (kind, card.session.clone())));
        match (supported.next(), supported.next()) {
            (Some(_), Some(_)) => ReaderState::Multiple,
            (Some((kind, session)), None) => ReaderState::Ready(kind, session),
            (None, _) if !self.cards.is_empty() => ReaderState::Unsupported,
            _ => last_error.map_or(ReaderState::Waiting, ReaderState::Error),
        }
    }
}

pub(crate) struct CardScanDialog {
    reader_state: ReaderState,
    secrets: [Entity<InputState>; 3],
    retain_number: bool,
    photo: bool,
    photo_with_number: bool,
    issuer_directory: Option<PathBuf>,
    issuer_name: Entity<InputState>,
    output_name: Entity<InputState>,
    wallet_folder: Option<PathBuf>,
    use_cose_mdoc: bool,
    show_settings: bool,
    error: Option<String>,
}

struct ScanValues {
    card: Card,
    values: [Zeroizing<String>; 3],
    retain_number: bool,
    photo: bool,
    photo_with_number: bool,
}

impl ScanValues {
    fn validate(&self) -> Result<(), String> {
        let [first, second, third] = &self.values;
        match self.card {
            Card::MyNumber => {
                crate::jpki_card::validate_pin4(first)?;
                if self.photo && !self.retain_number && !self.photo_with_number {
                    crate::jpki_card::validate_surface_code_b(second)
                        .map_err(|_| text("card-scan.invalid-surface-code").to_string())?;
                }
            }
            Card::Licence => {
                crate::jpki_card::validate_pin4(first)?;
                if !second.is_empty() {
                    crate::jpki_card::validate_pin4(second)?;
                }
            }
            Card::Passport => {
                if !(1..=9).contains(&first.len())
                    || !first
                        .bytes()
                        .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'<')
                    || [second, third]
                        .iter()
                        .any(|value| value.len() != 6 || !value.bytes().all(|b| b.is_ascii_digit()))
                {
                    return Err(text("card-scan.invalid-mrz").to_string());
                }
            }
        }
        Ok(())
    }

    fn card_input(&self) -> CardInput<'_> {
        let [first, second, third] = &self.values;
        match self.card {
            Card::MyNumber => CardInput::MyNumber {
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
            Card::Licence => CardInput::DriverLicense {
                pin1: first,
                pin2: (!second.is_empty()).then(|| second.as_str()),
            },
            Card::Passport => CardInput::Passport {
                number: first,
                birth: second,
                expiry: third,
            },
        }
    }
}

impl BaseEditor {
    pub(crate) fn open_card_scan(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.card_scan_running {
            return;
        }
        if self.card_scan.is_some() {
            self.sidebar_open = true;
            cx.notify();
            return;
        }
        self.end_text_edit(window, cx);
        if self.dialog.active {
            self.close_dialog(window, cx);
        }
        self.card_scan = Some(CardScanDialog {
            reader_state: ReaderState::Checking,
            secrets: std::array::from_fn(|_| cx.new(|cx| InputState::new(window, cx).masked(true))),
            retain_number: false,
            photo: false,
            photo_with_number: false,
            issuer_directory: None,
            issuer_name: cx.new(|cx| InputState::new(window, cx).default_value("scan.json")),
            output_name: cx.new(|cx| InputState::new(window, cx).default_value("identity.mdoc.cose")),
            wallet_folder: card_wallet_location::configured_folder(),
            use_cose_mdoc: true,
            show_settings: false,
            error: None,
        });
        self.sidebar_open = true;
        #[cfg(feature = "scenarios")]
        if let Some(fixture) = crate::scenario::native_card_evidence::reader() {
            let mut reader = ConnectedTransport::Fixture(fixture);
            let kind = Card::detect(&mut reader).expect("probe the synthetic card");
            self.card_scan.as_mut().unwrap().reader_state = kind.map_or(
                ReaderState::Unsupported,
                |card| ReaderState::Ready(card, Arc::new(Mutex::new(Some(reader)))),
            );
            cx.notify();
            return;
        }
        self.monitor_card_readers(window, cx);
    }

    fn monitor_card_readers(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(state) = self.card_scan.as_ref() else {
            return;
        };
        let form = state.issuer_name.entity_id();
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let mut monitor = CardMonitor::default();
            loop {
                let Some(running) = this
                    .update(cx, |editor, _| {
                        editor
                            .card_scan
                            .as_ref()
                            .filter(|state| state.issuer_name.entity_id() == form)
                            .map(|_| editor.card_scan_running)
                    })
                    .ok()
                    .flatten()
                else {
                    break;
                };
                if !running {
                    let (next_monitor, detected) = cx
                        .background_executor()
                        .spawn(async move {
                            let detected = monitor.poll();
                            (monitor, detected)
                        })
                        .await;
                    monitor = next_monitor;
                    let _ = this.update_in(cx, |editor, window, cx| {
                        let Some(state) = editor.card_scan.as_mut().filter(|state| {
                            state.issuer_name.entity_id() == form && !editor.card_scan_running
                        }) else {
                            return;
                        };
                        if state.reader_state != detected {
                            state.reader_state = detected;
                            state.secrets = std::array::from_fn(|_| {
                                cx.new(|cx| InputState::new(window, cx).masked(true))
                            });
                            state.retain_number = false;
                            state.photo = false;
                            state.photo_with_number = false;
                            cx.notify();
                        }
                    });
                }
                cx.background_executor()
                    .timer(Duration::from_millis(600))
                    .await;
            }
        })
        .detach();
    }

    fn choose_card_issuer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(state) = self.card_scan.as_ref() else {
            return;
        };
        let form = state.issuer_name.entity_id();
        let picked = ibis_office_base::scenario_prompt::prompt_for_paths(cx, PathPromptOptions {
            files: false,
            directories: true,
            extensions: Vec::new(),
            multiple: false,
            prompt: Some(text("card-scan.select-issuer").into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                if let Some(state) = this
                    .card_scan
                    .as_mut()
                    .filter(|state| state.issuer_name.entity_id() == form)
                {
                    state.issuer_directory = Some(path);
                    state.error = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn choose_wallet_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(state) = self.card_scan.as_ref() else {
            return;
        };
        let form = state.issuer_name.entity_id();
        let picked = card_wallet_location::pick_folder(
            state.wallet_folder.as_deref(),
            &text("card-scan.configure-wallet-folder"),
        );
        cx.spawn_in(window, async move |editor, cx| {
            let Ok(selection) = picked.await else { return };
            let _ = editor.update(cx, |editor, cx| {
                let Some(state) = editor
                    .card_scan
                    .as_mut()
                    .filter(|state| state.issuer_name.entity_id() == form)
                else {
                    return;
                };
                match selection {
                    Ok(Some(folder)) => match card_wallet_location::set_folder(folder.path()) {
                        Ok(()) => {
                            state.wallet_folder = Some(folder.path().to_owned());
                            state.error = None;
                        }
                        Err(error) => state.error = Some(error),
                    },
                    Ok(None) => return,
                    Err(error) => state.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn card_scan_panel(&self, cx: &mut Context<Self>) -> Option<SidebarPanel> {
        let state = self.card_scan.as_ref()?;
        let body = match &state.reader_state {
            ReaderState::Ready(card, _) => self.card_scan_fields(*card, state, cx),
            state => crate::chrome::panel_form().child(crate::chrome::panel_note(state.label())),
        }
        .children(crate::chrome::panel_message(
            state.error.as_deref().unwrap_or(""),
        ));

        let mut actions = crate::chrome::action_bar();
        if matches!(state.reader_state, ReaderState::Ready(..)) {
            actions = actions.action(
                ActionDefinition::new(
                    "card-scan-save",
                    text(if self.card_scan_running {
                        "card-scan.working"
                    } else {
                        "card-scan.save"
                    }),
                    ActionButtonKind::Primary,
                )
                .disabled(self.card_scan_running)
                .on_click(
                    cx.listener(|editor, _, window, cx| editor.scan_card_to_file(window, cx)),
                ),
            );
        }
        Some(SidebarPanel::with_footer(
            text("card-scan.title"),
            body.into_any_element(),
            actions.action(crate::chrome::dialog_cancel_definition(cx)),
        ))
    }

    fn card_scan_fields(&self, card: Card, state: &CardScanDialog, cx: &mut Context<Self>) -> Div {
        let mut body = crate::chrome::panel_form().child(
            div()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .child(text(card.title())),
        );
        let labels: &[&str] = match card {
            Card::MyNumber => &["card-scan.my-number-pin"],
            Card::Licence => &["card-scan.licence-pin1", "card-scan.licence-pin2"],
            Card::Passport => &[
                "card-scan.passport-number",
                "card-scan.passport-birth",
                "card-scan.passport-expiry",
            ],
        };
        for (label, field) in labels.iter().zip(&state.secrets) {
            body = body.child(div().text_sm().child(text(*label))).child(
                crate::chrome::transient_text_field(field)
                    .full_width()
                    .disabled(self.card_scan_running),
            );
        }
        if card == Card::MyNumber {
            body = body
                .child(crate::chrome::checkbox_button(
                    "card-scan-photo",
                    text("card-scan.include-photo"),
                    state.photo,
                    self.card_scan_running,
                    cx.listener(|editor, _, _, cx| {
                        if let Some(state) = editor.card_scan.as_mut() {
                            state.photo = !state.photo;
                            cx.notify();
                        }
                    }),
                ))
                .child(crate::chrome::checkbox_button(
                    "card-scan-retain-number",
                    text("card-scan.retain-number"),
                    state.retain_number,
                    self.card_scan_running,
                    cx.listener(|editor, _, _, cx| {
                        if let Some(state) = editor.card_scan.as_mut() {
                            state.retain_number = !state.retain_number;
                            cx.notify();
                        }
                    }),
                ))
                .children((state.photo && !state.retain_number).then(|| {
                    crate::chrome::checkbox_button(
                        "card-scan-photo-use-number",
                        text("card-scan.photo-use-number"),
                        state.photo_with_number,
                        self.card_scan_running,
                        cx.listener(|editor, _, _, cx| {
                            if let Some(state) = editor.card_scan.as_mut() {
                                state.photo_with_number = !state.photo_with_number;
                                cx.notify();
                            }
                        }),
                    )
                    .ml_4()
                }))
                .children(
                    (state.photo && !state.retain_number && !state.photo_with_number).then(|| {
                        crate::chrome::panel_form()
                            .child(div().text_sm().child(text("card-scan.surface-code")))
                            .child(
                                crate::chrome::transient_text_field(&state.secrets[1])
                                    .full_width()
                                    .disabled(self.card_scan_running),
                            )
                            .child(crate::chrome::panel_note(text(
                                "card-scan.surface-code-help",
                            )))
                    }),
                );
        }
        let issuer = state
            .issuer_directory
            .as_ref()
            .and_then(|path| path.file_name());
        body.child(
            gpui_kit::component::h_flex()
                .gap_2()
                .flex_wrap()
                .items_center()
                .child(
                    crate::chrome::action_button("card-scan-issuer")
                        .label(text(if issuer.is_some() {
                            "card-scan.change-issuer"
                        } else {
                            "card-scan.select-issuer"
                        }))
                        .disabled(self.card_scan_running)
                        .on_click(cx.listener(|editor, _, window, cx| {
                            editor.choose_card_issuer(window, cx)
                        })),
                )
                .children(
                    issuer
                        .map(|name| crate::chrome::panel_note(name.to_string_lossy().into_owned())),
                ),
        )
        .child(
            gpui_kit::component::h_flex().child(
                crate::chrome::action_button("card-scan-settings")
                    .ghost()
                    .label(text(if state.show_settings {
                        "card-scan.hide-settings"
                    } else {
                        "card-scan.show-settings"
                    }))
                    .disabled(self.card_scan_running)
                    .on_click(cx.listener(|editor, _, _, cx| {
                        if let Some(state) = editor.card_scan.as_mut() {
                            state.show_settings = !state.show_settings;
                            cx.notify();
                        }
                    })),
            ),
        )
        .children(
            state
                .show_settings
                .then(|| self.card_scan_settings(state, cx)),
        )
    }

    fn card_scan_settings(&self, state: &CardScanDialog, cx: &mut Context<Self>) -> Div {
        let body = crate::chrome::panel_form().pl_4();
        let body = body
            .child(crate::chrome::checkbox_button(
                "card-scan-use-cose-mdoc",
                text("card-scan.use-cose-mdoc"),
                state.use_cose_mdoc,
                self.card_scan_running,
                cx.listener(|editor, _, window, cx| {
                    if let Some(state) = editor.card_scan.as_mut() {
                        state.use_cose_mdoc = !state.use_cose_mdoc;
                        let current = state.output_name.read(cx).value().to_string();
                        let updated = if state.use_cose_mdoc && current == "identity.sorid" {
                            Some("identity.mdoc.cose")
                        } else if !state.use_cose_mdoc && current == "identity.mdoc.cose" {
                            Some("identity.sorid")
                        } else {
                            None
                        };
                        if let Some(next_name) = updated {
                            state.output_name =
                                cx.new(|cx| InputState::new(window, cx).default_value(next_name));
                        }
                        cx.notify();
                    }
                }),
            ))
            .child(div().text_sm().child(text("card-scan.issuer-name")))
            .child(
                crate::chrome::transient_text_field(&state.issuer_name)
                    .full_width()
                    .disabled(self.card_scan_running),
            )
            .child(div().text_sm().child(text("card-scan.output-name")))
            .child(
                crate::chrome::transient_text_field(&state.output_name)
                    .full_width()
                    .disabled(self.card_scan_running),
            );
        body.child(
            gpui_kit::component::h_flex()
                .gap_2()
                .flex_wrap()
                .child(
                    crate::chrome::action_button("card-scan-wallet-folder")
                        .disabled(self.card_scan_running)
                        .label(text("card-scan.configure-wallet-folder"))
                        .on_click(cx.listener(|editor, _, window, cx| {
                            editor.choose_wallet_folder(window, cx)
                        })),
                )
                .children(state.wallet_folder.as_ref().map(|_| {
                    crate::chrome::action_button("card-scan-wallet-folder-reset")
                        .disabled(self.card_scan_running)
                        .label(text("card-scan.reset-wallet-folder"))
                        .on_click(cx.listener(|editor, _, _, cx| {
                            if let Some(state) = editor.card_scan.as_mut() {
                                card_wallet_location::reset_folder();
                                state.wallet_folder = None;
                                cx.notify();
                            }
                        }))
                })),
        )
        .children(
            state
                .wallet_folder
                .as_ref()
                .map(|path| crate::chrome::panel_note(path.to_string_lossy().into_owned())),
        )
    }

    fn scan_card_to_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.card_scan_running {
            return;
        }
        let Some(state) = self.card_scan.as_mut() else {
            return;
        };
        let ReaderState::Ready(card, session) = &state.reader_state else {
            return;
        };
        let session = session.clone();
        let Some(issuer_directory) = state.issuer_directory.as_ref() else {
            state.error = Some(text("card-scan.issuer-required").to_string());
            cx.notify();
            return;
        };
        let issuer_name = state.issuer_name.read(cx).value();
        let output_name = state.output_name.read(cx).value();
        let (Some(issuer_name), Some(output_name)) = (
            file_name(issuer_name.as_str()),
            file_name(output_name.as_str()),
        ) else {
            state.show_settings = true;
            state.error = Some(text("card-scan.invalid-filename").to_string());
            cx.notify();
            return;
        };
        let use_cose_mdoc = state.use_cose_mdoc;
        let config = issuer_directory.join(issuer_name);
        let mut output_name = PathBuf::from(output_name);
        if use_cose_mdoc {
            if !output_name
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("cose"))
            {
                output_name.add_extension("mdoc.cose");
            }
        } else if !output_name
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("sorid"))
        {
            output_name.add_extension("sorid");
        }
        let input = ScanValues {
            card: *card,
            values: state
                .secrets
                .each_ref()
                .map(|input| Zeroizing::new(input.read(cx).value().to_string())),
            retain_number: state.retain_number,
            photo: state.photo,
            photo_with_number: state.photo_with_number,
        };
        if let Err(error) = input.validate() {
            state.error = Some(error);
            cx.notify();
            return;
        }
        // A folder grant lets the App Sandbox create the temporary and final
        // files in the same directory for an atomic, no-clobber save.
        let picked = card_wallet_location::pick_folder(
            state.wallet_folder.as_deref(),
            &text("card-scan.save-folder"),
        );
        state.secrets =
            std::array::from_fn(|_| cx.new(|cx| InputState::new(window, cx).masked(true)));
        state.error = None;
        self.card_scan_running = true;
        cx.notify();
        let closed = self.closed;
        cx.spawn_in(window, async move |this, cx| {
            let result = async {
                let Some(directory) = picked
                    .await
                    .map_err(|_| "Could not select the evidence path")??
                else {
                    return Ok::<_, String>(None);
                };
                let output = directory.path().join(output_name);
                let destination = output.clone();
                let (issuer, _) = cx
                    .background_executor()
                    .spawn(async move {
                        if destination.exists() {
                            return Err("The evidence output file already exists".into());
                        }
                        crate::card_evidence_cli::load_issuer_for_app(&config)
                    })
                    .await?;
                let active = |editor: &mut Self, _: &mut Context<Self>| {
                    editor.closed == closed && editor.card_scan.is_some()
                };
                if !this.update(cx, active).unwrap_or(false) {
                    return Ok(None);
                }
                let (bytes, loaded) = if use_cose_mdoc {
                    cx.background_executor()
                        .spawn(async move {
                            // Use the same PC/SC handle as detection. Never reconnect
                            // and apply the submitted PIN to a replacement card.
                            let mut reader = session
                                .lock()
                                .ok()
                                .and_then(|mut session| session.take())
                                .filter(ConnectedTransport::is_present)
                                .ok_or_else(|| text("card-scan.card-removed").to_string())?;
                            let hw_signer = HardwareDeviceKey::default_device_key();
                            let holder_pub = hw_signer.public_key()?;
                            let storage_key =
                                load_hardware_storage_key(DEFAULT_STORAGE_KEY_ALIAS)?;
                            let (bytes, preview) = card_evidence::capture_cose_mdoc(
                                &mut reader,
                                input.card_input(),
                                &issuer,
                                &holder_pub,
                                &storage_key,
                                DEFAULT_STORAGE_KEY_ALIAS.as_bytes(),
                            )?;
                            Ok::<_, String>((bytes, crate::read_file::load_card_preview(preview)?))
                        })
                        .await?
                } else {
                    let (binding, key) = card_evidence::passkey::mac::for_new_evidence().await?;
                    if !this.update(cx, active).unwrap_or(false) {
                        return Ok(None);
                    }
                    cx.background_executor()
                        .spawn(async move {
                            // Use the same PC/SC handle as detection. Never reconnect
                            // and apply the submitted PIN to a replacement card.
                            let mut reader = session
                                .lock()
                                .ok()
                                .and_then(|mut session| session.take())
                                .filter(ConnectedTransport::is_present)
                                .ok_or_else(|| text("card-scan.card-removed").to_string())?;
                            let (bytes, preview) = card_evidence::capture_with_passkey(
                                &mut reader,
                                input.card_input(),
                                &issuer,
                                &binding,
                                &key,
                            )?;
                            Ok::<_, String>((bytes, crate::read_file::load_card_preview(preview)?))
                        })
                        .await?
                };
                if !this.update(cx, active).unwrap_or(false) {
                    return Ok(None);
                }
                let destination = output.clone();
                cx.background_executor()
                    .spawn(async move { crate::card_evidence_cli::write_new(&destination, &bytes) })
                    .await?;
                Ok(Some((output, loaded, directory)))
            }
            .await;
            let _ = this.update_in(cx, |editor, window, cx| {
                editor.card_scan_running = false;
                if editor.closed == closed && editor.card_scan.is_some() {
                    match result {
                        Ok(Some((path, loaded, grant))) => {
                            editor.close_dialog(window, cx);
                            if editor.has_document {
                                crate::app::open_tab_or_window_with(
                                    cx,
                                    move |editor, window, cx| {
                                        editor.open_read(
                                            path,
                                            move || Ok(loaded),
                                            None,
                                            window,
                                            cx,
                                        );
                                        drop(grant);
                                    },
                                );
                            } else {
                                editor.open_read(path, move || Ok(loaded), None, window, cx);
                                drop(grant);
                            }
                        }
                        Ok(None) => {}
                        Err(error) => {
                            if let Some(state) = editor.card_scan.as_mut() {
                                state.error = Some(error);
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

pub(crate) async fn unlock_card_evidence(
    path: PathBuf,
    stamp: Option<crate::file_watch::DiskStamp>,
    cx: &AsyncWindowContext,
) -> Result<crate::read_file::Loaded, String> {
    use crate::file_watch::DiskStamp;

    let read_path = path.clone();
    let expected = stamp.clone();
    let changed = || text("card-scan.changed").to_string();
    let (bytes, binding) = cx
        .background_executor()
        .spawn(async move {
            if expected.is_none() || DiskStamp::stat(&read_path) != expected {
                return Err(changed());
            }
            let bytes = crate::read_file::read_card_evidence_bytes(&read_path)?;
            let binding = card_evidence::passkey::binding(&bytes)?;
            Ok::<_, String>((bytes, binding))
        })
        .await?;
    let key = card_evidence::passkey::mac::unlock(&binding).await?;
    cx.background_executor()
        .spawn(async move {
            if DiskStamp::stat(&path) != stamp {
                return Err(changed());
            }
            let preview = card_evidence::preview_with_passkey(&bytes, &binding, &key)?;
            crate::read_file::load_card_preview(preview)
        })
        .await
}

fn file_name(value: &str) -> Option<&str> {
    let name = value.trim();
    (std::path::Path::new(name).file_name()? == name).then_some(name)
}

#[cfg(test)]
mod tests {
    use super::Card;
    use crate::{
        jpdl_card::AID_JPDL_DF1,
        jpki_card::{AID_CARD_AP, CardTransport},
        passport_card::AID_EPASSPORT,
    };

    struct DetectionCard<'a> {
        selected: Option<&'a [u8]>,
        probes: usize,
    }

    impl CardTransport for DetectionCard<'_> {
        fn transmit(&mut self, apdu: &[u8]) -> Result<Vec<u8>, String> {
            let [0x00, 0xA4, 0x04, 0x0C, len, aid @ ..] = apdu else {
                panic!("detection must only send SELECT by AID");
            };
            assert_eq!(usize::from(*len), aid.len());
            self.probes += 1;
            Ok(if self.selected == Some(aid) {
                vec![0x90, 0x00]
            } else {
                vec![0x6A, 0x82]
            })
        }
    }

    #[test]
    fn card_scan_detects_supported_cards_without_authentication() {
        let cases: [(Option<&[u8]>, Option<Card>, usize); 4] = [
            (Some(&AID_CARD_AP), Some(Card::MyNumber), 1),
            (Some(&AID_JPDL_DF1), Some(Card::Licence), 2),
            (Some(&AID_EPASSPORT), Some(Card::Passport), 3),
            (None, None, 3),
        ];
        for (selected, expected, probes) in cases {
            let mut card = DetectionCard {
                selected,
                probes: 0,
            };
            assert_eq!(Card::detect(&mut card), Ok(expected));
            assert_eq!(card.probes, probes);
        }
    }
}
