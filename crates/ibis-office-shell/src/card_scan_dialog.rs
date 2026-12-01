// SPDX-License-Identifier: AGPL-3.0-only

use std::path::PathBuf;

use gpui_kit::component::Selectable as _;
use gpui_kit::component::input::InputState;
use gpui_kit::*;
use zeroize::Zeroizing;

use crate::card_evidence::{self, CardInput};
use crate::chrome::{ActionButtonKind, ActionDefinition, SidebarPanel};
use crate::editor::SlideEditor;
use crate::i18n::text;
use crate::jpki_card::pcsc_native::PcscCardTransport;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Card {
    #[default]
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
}

pub(crate) struct CardScanDialog {
    card: Card,
    secrets: [Entity<InputState>; 3],
    purpose: Entity<InputState>,
    retain_number: bool,
    photo: bool,
    issuer_directory: Option<PathBuf>,
    issuer_name: Entity<InputState>,
    output_name: Entity<InputState>,
    error: Option<String>,
}

struct ScanValues {
    card: Card,
    values: [Zeroizing<String>; 3],
    purpose: Option<String>,
    photo: bool,
}

impl ScanValues {
    fn validate(&self) -> Result<(), String> {
        let [first, second, third] = &self.values;
        match self.card {
            Card::MyNumber => {
                crate::jpki_card::validate_pin4(first)?;
                if self.photo && self.purpose.is_none() {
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
                number_purpose: self.purpose.as_deref(),
                read_surface: self.photo,
                surface_code_b: (self.photo && self.purpose.is_none()).then(|| second.as_str()),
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

impl SlideEditor {
    pub(crate) fn open_card_scan(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.card_scan_running {
            return;
        }
        self.end_text_edit(window, cx);
        if self.dialog.active {
            self.close_dialog(window, cx);
        }
        self.card_scan = Some(CardScanDialog {
            card: Card::MyNumber,
            secrets: std::array::from_fn(|_| cx.new(|cx| InputState::new(window, cx).masked(true))),
            purpose: cx.new(|cx| InputState::new(window, cx)),
            retain_number: false,
            photo: false,
            issuer_directory: None,
            issuer_name: cx.new(|cx| InputState::new(window, cx).default_value("scan.json")),
            output_name: cx.new(|cx| InputState::new(window, cx).default_value("identity.sorid")),
            error: None,
        });
        self.sidebar_open = true;
        cx.notify();
    }

    fn select_card_kind(&mut self, card: Card, window: &mut Window, cx: &mut Context<Self>) {
        let Some(state) = self.card_scan.as_mut() else {
            return;
        };
        if state.card == card {
            return;
        }
        state.card = card;
        state.secrets =
            std::array::from_fn(|_| cx.new(|cx| InputState::new(window, cx).masked(true)));
        state.error = None;
        cx.notify();
    }

    fn choose_card_issuer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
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
                if let Some(state) = this.card_scan.as_mut() {
                    state.issuer_directory = Some(path);
                    state.error = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(crate) fn card_scan_panel(&self, cx: &mut Context<Self>) -> Option<SidebarPanel> {
        let state = self.card_scan.as_ref()?;
        let card = state.card;
        let mut body = crate::chrome::panel_form()
            .child(crate::chrome::panel_note(text("card-scan.card-prompt")))
            .child(
                gpui_kit::component::h_flex().gap_2().flex_wrap().children(
                    [Card::MyNumber, Card::Licence, Card::Passport]
                        .into_iter()
                        .enumerate()
                        .map(|(index, kind)| {
                            crate::chrome::action_button(("card-scan-type", index))
                                .selected(kind == card)
                                .label(text(kind.title()))
                                .on_click(cx.listener(move |editor, _, window, cx| {
                                    editor.select_card_kind(kind, window, cx)
                                }))
                        }),
                ),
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
            body = body
                .child(div().text_sm().child(text(*label)))
                .child(crate::chrome::transient_text_field(field).full_width());
        }
        if card == Card::MyNumber {
            body = body
                .child(
                    crate::chrome::action_button("card-scan-retain-number")
                        .selected(state.retain_number)
                        .label(text("card-scan.retain-number"))
                        .on_click(cx.listener(|editor, _, _, cx| {
                            if let Some(state) = editor.card_scan.as_mut() {
                                state.retain_number = !state.retain_number;
                                cx.notify();
                            }
                        })),
                )
                .children(state.retain_number.then(|| {
                    crate::chrome::panel_form()
                        .child(div().text_sm().child(text("card-scan.number-purpose")))
                        .child(crate::chrome::transient_text_field(&state.purpose).full_width())
                }))
                .child(
                    crate::chrome::action_button("card-scan-photo")
                        .selected(state.photo)
                        .label(text("card-scan.include-photo"))
                        .on_click(cx.listener(|editor, _, _, cx| {
                            if let Some(state) = editor.card_scan.as_mut() {
                                state.photo = !state.photo;
                                cx.notify();
                            }
                        })),
                )
                .children((state.photo && !state.retain_number).then(|| {
                    crate::chrome::panel_form()
                        .child(div().text_sm().child(text("card-scan.surface-code")))
                        .child(crate::chrome::transient_text_field(&state.secrets[1]).full_width())
                        .child(crate::chrome::panel_note(text(
                            "card-scan.surface-code-help",
                        )))
                }));
        }
        body = body.child(
            gpui_kit::component::h_flex()
                .gap_2()
                .items_center()
                .child(
                    crate::chrome::action_button("card-scan-issuer")
                        .label(text("card-scan.select-issuer"))
                        .on_click(cx.listener(|editor, _, window, cx| {
                            editor.choose_card_issuer(window, cx)
                        })),
                )
                .children(
                    state
                        .issuer_directory
                        .as_ref()
                        .and_then(|p| p.file_name())
                        .map(|name| div().text_sm().child(name.to_string_lossy().into_owned())),
                ),
        );
        body = body
            .child(div().text_sm().child(text("card-scan.issuer-name")))
            .child(crate::chrome::transient_text_field(&state.issuer_name).full_width())
            .child(div().text_sm().child(text("card-scan.output-name")))
            .child(crate::chrome::transient_text_field(&state.output_name).full_width());
        body = body.children(crate::chrome::panel_message(
            state.error.as_deref().unwrap_or(""),
        ));
        let actions = crate::chrome::action_bar()
            .action(
                ActionDefinition::new(
                    "card-scan-save",
                    text("card-scan.save"),
                    ActionButtonKind::Primary,
                )
                .on_click(
                    cx.listener(|editor, _, window, cx| editor.scan_card_to_file(window, cx)),
                ),
            )
            .action(crate::chrome::dialog_cancel_definition(cx));
        Some(SidebarPanel::with_footer(
            text("card-scan.title"),
            body.into_any_element(),
            actions,
        ))
    }

    fn scan_card_to_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.card_scan_running {
            return;
        }
        let Some(state) = self.card_scan.as_mut() else {
            return;
        };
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
            state.error = Some(text("card-scan.invalid-filename").to_string());
            cx.notify();
            return;
        };
        let config = issuer_directory.join(issuer_name);
        let mut output_name = PathBuf::from(output_name);
        if !output_name
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("sorid"))
        {
            output_name.add_extension("sorid");
        }
        let purpose = if state.card == Card::MyNumber && state.retain_number {
            let purpose = state.purpose.read(cx).value().trim().to_owned();
            if purpose.is_empty() {
                state.error = Some(text("card-scan.number-purpose-required").to_string());
                cx.notify();
                return;
            }
            Some(purpose)
        } else {
            None
        };
        let input = ScanValues {
            card: state.card,
            values: state
                .secrets
                .each_ref()
                .map(|input| Zeroizing::new(input.read(cx).value().to_string())),
            purpose,
            photo: state.photo,
        };
        if let Err(error) = input.validate() {
            state.error = Some(error);
            cx.notify();
            return;
        }
        // A folder grant lets the App Sandbox create the temporary and final
        // files in the same directory for an atomic, no-clobber save.
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            extensions: Vec::new(),
            multiple: false,
            prompt: Some(text("card-scan.save-folder").into()),
        });
        self.close_dialog(window, cx);
        self.card_scan_running = true;
        let closed = self.closed;
        cx.spawn_in(window, async move |this, cx| {
            let result = async {
                let Some(directory) = picked
                    .await
                    .map_err(|_| "Could not select the evidence path")?
                    .map_err(|error| error.to_string())?
                    .and_then(|paths| paths.into_iter().next())
                else {
                    return Ok::<_, String>(None);
                };
                let output = directory.join(output_name);
                let destination = output.clone();
                let (issuer, reader) = cx
                    .background_executor()
                    .spawn(async move {
                        if destination.exists() {
                            return Err("The evidence output file already exists".into());
                        }
                        crate::card_evidence_cli::load_issuer_for_app(&config)
                    })
                    .await?;
                let (binding, key) = card_evidence::passkey::mac::for_new_evidence().await?;
                let destination = output.clone();
                let loaded = cx
                    .background_executor()
                    .spawn(async move {
                        let mut reader = PcscCardTransport::connect(reader.as_deref())?;
                        let (bytes, preview) = card_evidence::capture_with_passkey(
                            &mut reader,
                            input.card_input(),
                            &issuer,
                            &binding,
                            &key,
                        )?;
                        crate::card_evidence_cli::write_new(&destination, &bytes)?;
                        crate::read_file::load_card_preview(preview)
                    })
                    .await?;
                Ok(Some((output, loaded)))
            }
            .await;
            let _ = this.update_in(cx, |editor, window, cx| {
                editor.card_scan_running = false;
                if editor.closed != closed {
                    return;
                }
                match result {
                    Ok(Some((path, loaded))) if !editor.has_document => {
                        editor.open_read(path, move || Ok(loaded), None, window, cx);
                    }
                    Ok(Some((path, loaded))) => {
                        crate::app::open_tab_or_window_with(cx, move |editor, window, cx| {
                            editor.open_read(path, move || Ok(loaded), None, window, cx);
                        });
                    }
                    Ok(None) => {}
                    Err(error) => editor.show_alert(text("card-scan.title"), error.into(), cx),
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
