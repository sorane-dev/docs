// SPDX-License-Identifier: AGPL-3.0-only

//! Exercise the macOS card workflow across two fresh application processes.
//! Only the card reader, Passkey authenticator and native dialogs are simulated.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;

use gpui_kit::*;
use ring::hmac;
use serde_json::{Value, json};
use sorane_vc::sd_jwt::{Es256KeyPair, base64url_decode, verify_es256};
use sorane_vc::sd_jwt_import::parse_sd_jwt;
use zeroize::Zeroizing;

use super::{Scenario, button_probe as buttons};
use crate::card_evidence::{self, fixture::MyNumberFixture, passkey};
use crate::i18n::text;

const SCENARIO: &str = "shell::native_card_evidence_roundtrip";
const CREDENTIAL: &[u8] = b"native-card-scenario-credential";
const ISSUER: &str = "https://issuer.example";
const VERIFIER: &str = "x509_san_dns:verifier.example";
const RESPONSE_URI: &str = "https://verifier.example/response";
const NONCE: &str = "card-scenario-nonce";

#[derive(Default)]
struct Devices {
    folder: Option<PathBuf>,
    folder_picks: usize,
    has_reader: bool,
    wrong_prf: bool,
    passkey_calls: usize,
}

thread_local! {
    static DEVICES: RefCell<Option<Devices>> = const { RefCell::new(None) };
}

struct DeviceScope;

impl DeviceScope {
    fn new(has_reader: bool) -> Self {
        DEVICES.with(|devices| {
            assert!(devices.borrow().is_none());
            *devices.borrow_mut() = Some(Devices {
                has_reader,
                ..Devices::default()
            });
        });
        Self
    }
}

impl Drop for DeviceScope {
    fn drop(&mut self) {
        DEVICES.with(|devices| devices.borrow_mut().take());
    }
}

fn with_devices<T>(f: impl FnOnce(&mut Devices) -> T) -> Option<T> {
    DEVICES.with(|devices| devices.borrow_mut().as_mut().map(f))
}

pub(crate) fn reader() -> Option<MyNumberFixture> {
    with_devices(|devices| {
        assert!(
            devices.has_reader,
            "reopening must not contact a card reader"
        );
        MyNumberFixture::default()
    })
}

pub(crate) fn take_wallet_folder() -> Option<Option<PathBuf>> {
    with_devices(|devices| {
        devices.folder_picks += 1;
        devices.folder.take()
    })
}

fn prf(salt: &[u8; 32], wrong: bool) -> Zeroizing<[u8; 32]> {
    let key = hmac::Key::new(hmac::HMAC_SHA256, &[u8::from(wrong); 32]);
    Zeroizing::new(hmac::sign(&key, salt).as_ref().try_into().unwrap())
}

pub(crate) fn evaluate_passkey(
    id: &[u8],
    salt: &[u8; 32],
) -> Option<Result<(Vec<u8>, Zeroizing<[u8; 32]>), String>> {
    with_devices(|devices| {
        devices.passkey_calls += 1;
        if (id.is_empty() && !devices.has_reader) || (!id.is_empty() && id != CREDENTIAL) {
            return Err("Unexpected Passkey credential for the scenario".into());
        }
        Ok((CREDENTIAL.into(), prf(salt, devices.wrong_prf)))
    })
}

pub fn all() -> [(&'static str, fn()); 1] {
    [(SCENARIO, run)]
}

fn run() {
    if let Some(phase) = std::env::var_os("SORANE_CARD_SCENARIO_PHASE") {
        let directory = std::env::var_os("SORANE_CARD_SCENARIO_DIR").expect("scenario directory");
        let directory = Path::new(&directory);
        match phase.to_str() {
            Some("capture") => capture(directory),
            Some("reopen") => reopen_and_present(directory),
            _ => panic!("invalid native card scenario phase"),
        }
        return;
    }

    let directory = tempfile::tempdir().unwrap();
    let app_data = directory.path().join("app-data");
    std::fs::create_dir(&app_data).unwrap();
    for phase in ["capture", "reopen"] {
        let output = Command::new(std::env::current_exe().unwrap())
            .arg(SCENARIO)
            .env("SORANE_CARD_SCENARIO_PHASE", phase)
            .env("SORANE_CARD_SCENARIO_DIR", directory.path())
            .env("IBIS_DATA_DIR", &app_data)
            .env("IBIS_SETTINGS_DIR", &app_data)
            .env("IBIS_SCENARIO_TIMEOUT", "90")
            .output()
            .expect("start a fresh application process");
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("scenario result: ok. 1 passed; 0 failed;"),
            "{phase}: {}\n{stdout}\n{}",
            output.status,
            String::from_utf8_lossy(&output.stderr),
        );
        println!("native card evidence {phase}: passed in a separate application process");
    }
}

fn issuer_key() -> Es256KeyPair {
    Es256KeyPair::from_secret_bytes([7; 32]).unwrap()
}

fn capture(directory: &Path) {
    let _devices = DeviceScope::new(true);
    let issuer = directory.join("issuer");
    std::fs::create_dir(&issuer).unwrap();
    std::fs::write(
        issuer.join("signer.jwk"),
        issuer_key().to_private_jwk_json(),
    )
    .unwrap();
    std::fs::write(
        issuer.join("signer.der"),
        include_bytes!("../../test/identity/signer.der"),
    )
    .unwrap();
    std::fs::write(
        issuer.join("scan.json"),
        json!({
            "issuer": ISSUER,
            "issuer_jwk": "signer.jwk",
            "signer_chain": ["signer.der"],
        })
        .to_string(),
    )
    .unwrap();

    let _buttons = buttons::Probe::new();
    let mut scene = Scenario::start_view();
    scene.size(1200., 950.);
    buttons::input_scope(true);
    scene.update(|_, window, cx| {
        window.dispatch_action(Box::new(crate::actions::ReadIdentityCard), cx)
    });
    let pin = scene.with(|_, cx| {
        let inputs = buttons::inputs(cx);
        assert_eq!(inputs.len(), 1, "the My Number scan form asks for its PIN");
        inputs[0].clone()
    });
    buttons::input_scope(false);
    assert_eq!(
        buttons::toggle_of("card-scan-photo").map(|state| state.0),
        Some(false)
    );
    assert_eq!(
        buttons::toggle_of("card-scan-retain-number").map(|state| state.0),
        Some(false)
    );
    buttons::click(&mut scene, "card-scan-issuer");
    scene.answer_path_prompt(|_| Some(vec![issuer]));
    buttons::click(&mut scene, "card-scan-settings");
    buttons::click(&mut scene, "card-scan-use-cose-mdoc");

    let evidence = directory.join("identity.sorid");
    scene.update(|_, window, cx| pin.update(cx, |input, cx| input.set_value("1234", window, cx)));
    buttons::click(&mut scene, "card-scan-save");
    assert_eq!(with_devices(|devices| devices.folder_picks), Some(1));
    assert!(
        !evidence.exists(),
        "cancelling the folder picker leaves no evidence"
    );
    assert_eq!(with_devices(|devices| devices.passkey_calls), Some(0));
    let pin = {
        buttons::input_scope(true);
        scene.settle();
        let pin = scene.with(|_, cx| buttons::inputs(cx)[0].clone());
        buttons::input_scope(false);
        pin
    };
    with_devices(|devices| devices.folder = Some(directory.to_owned()));
    scene.update(|_, window, cx| pin.update(cx, |input, cx| input.set_value("1234", window, cx)));
    buttons::click(&mut scene, "card-scan-save");
    scene.wait(1000);
    assert!(
        scene.with(|editor, _| editor.structured_code_view.is_some()),
        "show the saved evidence"
    );
    let bytes = std::fs::read(&evidence).expect("saved Passkey-protected evidence");
    assert!(bytes.starts_with(card_evidence::PASSKEY_EVIDENCE_HEADER));
    for private in ["試験 太郎", "架空住所", card_evidence::fixture::NUMBER] {
        assert!(
            !bytes
                .windows(private.len())
                .any(|part| part == private.as_bytes())
        );
    }
    let binding = passkey::binding(&bytes).unwrap();
    let preview =
        card_evidence::preview_with_passkey(&bytes, &binding, &prf(&binding.salt, false)).unwrap();
    assert_eq!(preview.fields["name"], "試験 太郎");
    assert!(preview.number.is_none() && preview.photo.is_none());
    let saved_id = directory.join("app-data/ibisOffice/card-evidence/passkey-id");
    assert_eq!(std::fs::read(saved_id).unwrap(), CREDENTIAL);
}

fn reopen_and_present(directory: &Path) {
    let _devices = DeviceScope::new(false);
    let _buttons = buttons::Probe::new();
    let mut scene = Scenario::start_view();
    let evidence = directory.join("identity.sorid");
    let original = std::fs::read(&evidence).expect("evidence from the earlier process");

    with_devices(|devices| devices.wrong_prf = true);
    let path = evidence.clone();
    scene.update(|editor, window, cx| editor.open_path_or_raise(path, window, cx));
    scene.wait(500);
    assert!(scene.with(|editor, _| !editor.loading && editor.structured_code_view.is_none()));
    assert!(
        scene
            .status_texts()
            .iter()
            .any(|status| status.contains("The Passkey could not unlock this evidence"))
    );

    with_devices(|devices| devices.wrong_prf = false);
    scene.update(|editor, window, cx| editor.open_path_or_raise(evidence.clone(), window, cx));
    scene.wait(500);
    assert!(scene.with(|editor, _| editor.structured_code_view.is_some()));
    assert!(
        buttons::bounds("card-present").is_some(),
        "the reopened evidence can be presented"
    );

    let request = directory.join("request.json");
    std::fs::write(
        &request,
        json!({
            "format": "sd_jwt",
            "credential_id": "identity",
            "client_id": VERIFIER,
            "response_uri": RESPONSE_URI,
            "nonce": NONCE,
            "claims": ["name"],
        })
        .to_string(),
    )
    .unwrap();

    let reviews = Rc::new(RefCell::new(Vec::new()));
    let pending = Rc::new(RefCell::new(None));
    let (recorded, reply) = (reviews.clone(), pending.clone());
    scene.update(move |_, _, cx| {
        cx.set_prompt_builder(move |_, title, detail, actions, handle, window, cx| {
            let prompt = cx.new(|cx| PromptReply(cx.focus_handle()));
            if title == text("card-presentation.confirm").as_ref() {
                recorded
                    .borrow_mut()
                    .push(detail.expect("review detail").to_owned());
                assert_eq!(actions[0].label(), &text("card-presentation.save"));
                assert_eq!(actions[1].label(), &text("_shell.cancel"));
                *reply.borrow_mut() = Some(prompt.downgrade());
            } else {
                assert_eq!(title, text("card-presentation.saved").as_ref());
            }
            handle.with_view(prompt, window, cx)
        });
    });

    let output = directory.join("request.vp.json");
    let review = |scene: &mut Scenario, answer| {
        buttons::click(scene, "card-present");
        scene.answer_path_prompt(|options| {
            assert!(options.files && !options.directories);
            Some(vec![request.clone()])
        });
        let prompt = pending
            .borrow_mut()
            .take()
            .and_then(|prompt| prompt.upgrade())
            .expect("a confirmation waits for the user's decision");
        scene.update(|_, _, cx| prompt.update(cx, |_, cx| cx.emit(PromptResponse(answer))));
    };
    review(&mut scene, 1);
    assert_eq!(reviews.borrow().len(), 1);
    assert!(
        !output.exists(),
        "declining the presentation leaves no file"
    );
    assert_eq!(with_devices(|devices| devices.passkey_calls), Some(2));

    review(&mut scene, 0);
    scene.answer_path_prompt(|options| {
        assert!(options.directories && !options.files);
        Some(vec![directory.to_owned()])
    });
    scene.wait(500);
    assert_eq!(reviews.borrow().len(), 2);
    for review in reviews.borrow().iter() {
        assert!(
            review.contains(VERIFIER)
                && review.contains(RESPONSE_URI)
                && review.contains("\"name\"")
        );
    }
    let vp: Value =
        serde_json::from_slice(&std::fs::read(output).expect("approved presentation")).unwrap();
    let token = vp["identity"][0].as_str().expect("SD-JWT presentation");
    verify_presentation(token);
    assert_eq!(
        std::fs::read(evidence).unwrap(),
        original,
        "presentation leaves the evidence intact"
    );
}

struct PromptReply(FocusHandle);
impl Focusable for PromptReply {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.0.clone()
    }
}
impl EventEmitter<PromptResponse> for PromptReply {}
impl Render for PromptReply {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

fn verify_presentation(token: &str) {
    let parsed = parse_sd_jwt(token, Some(&issuer_key().to_public_jwk_json())).unwrap();
    assert_eq!(parsed.signature_valid, Some(true));
    assert_eq!(parsed.kb_sd_hash_valid, Some(true));
    let disclosed: Vec<_> = parsed
        .claims
        .iter()
        .filter(|claim| claim.selective)
        .collect();
    assert_eq!(disclosed.len(), 1);
    assert_eq!(disclosed[0].path, "name");
    assert_eq!(disclosed[0].value.as_str(), Some("試験 太郎"));
    assert!(
        parsed
            .claims
            .iter()
            .all(|claim| !matches!(claim.path.as_str(), "my_number" | "face_photo" | "address"))
    );

    let jwt_payload = |jwt: &str| -> Value {
        let payload = base64url_decode(jwt.split('.').nth(1).unwrap()).unwrap();
        serde_json::from_slice(&payload).unwrap()
    };
    let issuer_claims = jwt_payload(token.split('~').next().unwrap());
    let holder = &issuer_claims["cnf"]["jwk"];
    let coordinate = |name: &str| -> [u8; 32] {
        base64url_decode(holder[name].as_str().unwrap())
            .unwrap()
            .try_into()
            .unwrap()
    };
    let kb_jwt = token.rsplit_once('~').unwrap().1;
    let (message, signature) = kb_jwt.rsplit_once('.').unwrap();
    let signature = base64url_decode(signature).unwrap().try_into().unwrap();
    assert!(verify_es256(
        &coordinate("x"),
        &coordinate("y"),
        message.as_bytes(),
        &signature
    ));
    let binding = jwt_payload(kb_jwt);
    assert_eq!(binding["nonce"], NONCE);
    assert_eq!(binding["aud"], VERIFIER);
}
