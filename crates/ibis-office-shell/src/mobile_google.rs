// SPDX-License-Identifier: AGPL-3.0-only

use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use futures::channel::oneshot;
use reqwest::blocking::{Client, Response};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use url::Url;

const API: &str = "https://docs.sorane.dev/api/google/mobile";
pub(crate) const CHAT_BASE: &str = "https://docs.sorane.dev/api/google/mobile/chat";
const DEFAULT_MODEL: &str = "gemini-3.5-flash-lite";

pub(crate) struct Login {
    pub url: Url,
    verifier: String,
    challenge: String,
    callback: oneshot::Receiver<Result<String, String>>,
}

struct PendingLogin {
    challenge: String,
    callback: oneshot::Sender<Result<String, String>>,
}

#[derive(Deserialize, Serialize)]
pub(crate) struct Session {
    token: String,
    email: String,
    #[serde(default)]
    model: String,
    #[serde(default)]
    id: String,
}

static PENDING: Mutex<Option<PendingLogin>> = Mutex::new(None);
static SESSION: OnceLock<Mutex<Option<Session>>> = OnceLock::new();

#[cfg(target_os = "android")]
use gpui_android::{load_google_session, store_google_session};
#[cfg(target_os = "ios")]
use gpui_ios::{load_google_session, store_google_session};

fn session_slot() -> &'static Mutex<Option<Session>> {
    SESSION.get_or_init(|| {
        let saved = load_google_session()
            .and_then(|value| serde_json::from_str::<Session>(&value).ok())
            .filter(|session| {
                is_sealed_token(&session.token)
                    && !session.id.is_empty()
                    && !session.model.is_empty()
            });
        Mutex::new(saved)
    })
}

pub(crate) fn begin_login() -> Result<Login, String> {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).map_err(|_| "Google ログインを開始できませんでした。")?;
    let verifier = URL_SAFE_NO_PAD.encode(bytes);
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let mut url = Url::parse(&format!("{API}/login")).expect("fixed OAuth URL");
    url.query_pairs_mut()
        .append_pair("code_challenge", &challenge);
    let (sender, callback) = oneshot::channel();
    *PENDING.lock().unwrap() = Some(PendingLogin {
        challenge: challenge.clone(),
        callback: sender,
    });
    Ok(Login {
        url,
        verifier,
        challenge,
        callback,
    })
}

impl Login {
    pub(crate) async fn finish(mut self, cx: &gpui_kit::AsyncApp) -> Result<Session, String> {
        use futures::future::{Either, select};

        let timeout = Box::pin(cx.background_executor().timer(Duration::from_secs(600)));
        let result = match select(&mut self.callback, timeout).await {
            Either::Left((Ok(result), _)) => result,
            Either::Left((Err(_), _)) => Err("Google ログインが中断されました。".into()),
            Either::Right(_) => {
                let mut pending = PENDING.lock().unwrap();
                if pending
                    .as_ref()
                    .is_some_and(|login| login.challenge == self.challenge)
                {
                    *pending = None;
                }
                Err("Google ログインの有効時間が過ぎました。".into())
            }
        };
        let ticket = result?;
        cx.background_executor()
            .spawn(async move { exchange(&ticket, &self.verifier) })
            .await
    }
}

/// Called by the native URL dispatcher before treating incoming URLs as documents.
pub fn receive_callback(raw: &str) -> bool {
    let Ok(url) = Url::parse(raw) else {
        return false;
    };
    if url.scheme() != "dev.sorane.docs"
        || url.host_str() != Some("google-oauth")
        || url.path() != "/callback"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
        || url.fragment().is_some()
    {
        return false;
    }
    let mut pending = PENDING.lock().unwrap();
    let mut args = url.query_pairs();
    let challenge = args.find_map(|(key, value)| (key == "challenge").then_some(value));
    if !pending
        .as_ref()
        .is_some_and(|login| challenge.as_deref() == Some(login.challenge.as_str()))
    {
        return true;
    }
    let result = url
        .query_pairs()
        .find_map(|(key, value)| (key == "ticket").then(|| value.into_owned()))
        .filter(|ticket| ticket.len() <= 4096 && is_sealed_token(ticket))
        .ok_or_else(|| "Google ログインがキャンセルされました。".to_string());
    if let Some(login) = pending.take() {
        let _ = login.callback.send(result);
    }
    true
}

pub(crate) fn login_pending() -> bool {
    PENDING.lock().unwrap().is_some()
}

pub(crate) fn cancel_login() {
    if let Some(login) = PENDING.lock().unwrap().take() {
        let _ = login
            .callback
            .send(Err("Google ログインがキャンセルされました。".into()));
    }
}

fn is_sealed_token(value: &str) -> bool {
    value.split_once('.').is_some_and(|(iv, payload)| {
        iv.len() == 16
            && !payload.is_empty()
            && iv
                .bytes()
                .chain(payload.bytes())
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    })
}

pub(crate) fn http_client(timeout: Duration) -> Result<Client, String> {
    Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(15))
        .timeout(timeout)
        .build()
        .map_err(|err| format!("HTTPS クライアントを作成できませんでした: {err}"))
}

pub(crate) fn response_error(response: Response) -> String {
    use std::io::Read as _;
    let status = response.status();
    let mut body = Vec::new();
    let _ = response.take(4096).read_to_end(&mut body);
    let detail = String::from_utf8_lossy(&body);
    let error = serde_json::from_slice::<serde_json::Value>(&body).ok();
    match error.as_ref().and_then(|body| body["error"].as_str()) {
        Some("unauthorized" | "google_token_exchange_failed") => {
            "Google ログインをやり直してください。".into()
        }
        Some("gemini_scope_required") => {
            "Google アカウントに Gemini の利用が許可されていません。".into()
        }
        _ => format!("HTTP {}: {}", status.as_u16(), detail.trim()),
    }
}

fn exchange(ticket: &str, verifier: &str) -> Result<Session, String> {
    let client = http_client(Duration::from_secs(30))?;
    let request = serde_json::json!({ "ticket": ticket, "code_verifier": verifier });
    let response = client
        .post(format!("{API}/exchange"))
        .header("Content-Type", "application/json")
        .body(request.to_string())
        .send()
        .map_err(|err| format!("Google ログインの結果を受け取れませんでした: {err}"))?;
    if !response.status().is_success() {
        return Err(response_error(response));
    }
    let mut session: Session = serde_json::from_reader(response)
        .map_err(|_| "Google ログインの応答を読み取れませんでした。".to_string())?;
    if !is_sealed_token(&session.token) {
        return Err("Google ログインのセッションが無効です。".into());
    }
    let catalog = client
        .get(format!("{API}/models"))
        .bearer_auth(&session.token)
        .send()
        .map_err(|err| format!("Gemini のモデルを取得できませんでした: {err}"))?;
    if !catalog.status().is_success() {
        return Err(response_error(catalog));
    }
    if let Some(token) = refreshed_token(&catalog) {
        session.token = token;
    }
    let catalog: crate::ai_client::BrowserCatalog = serde_json::from_reader(catalog)
        .map_err(|_| "Gemini のモデル一覧を読み取れませんでした。".to_string())?;
    session.id = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    session.model = catalog
        .models
        .iter()
        .find(|model| model.key == DEFAULT_MODEL)
        .or_else(|| {
            catalog
                .models
                .iter()
                .find(|model| model.key == "gemini-3.8-flash")
        })
        .map(|model| model.key.clone())
        .unwrap_or_else(|| DEFAULT_MODEL.into());
    Ok(session)
}

fn persist(session: &Session) -> bool {
    serde_json::to_string(session).is_ok_and(|value| store_google_session(Some(&value)))
}

pub(crate) fn install_session(session: Session) -> Result<(), String> {
    let mut slot = session_slot().lock().unwrap();
    if !persist(&session) {
        return Err("端末の安全なストレージに Google セッションを保存できませんでした。".into());
    }
    *slot = Some(session);
    Ok(())
}

pub(crate) fn sign_out() -> Result<(), String> {
    let mut slot = session_slot().lock().unwrap();
    if !store_google_session(None) {
        return Err("端末から Google セッションを削除できませんでした。".into());
    }
    *slot = None;
    Ok(())
}

pub(crate) fn account() -> Option<(String, String)> {
    session_slot()
        .lock()
        .unwrap()
        .as_ref()
        .map(|session| (session.email.clone(), session.model.clone()))
}

pub(crate) fn connection() -> Option<(String, String)> {
    session_slot()
        .lock()
        .unwrap()
        .as_ref()
        .map(|session| (session.id.clone(), session.model.clone()))
}

pub(crate) fn token(id: &str) -> Option<String> {
    session_slot()
        .lock()
        .unwrap()
        .as_ref()
        .filter(|session| session.id == id)
        .map(|session| session.token.clone())
}

fn refreshed_token(response: &Response) -> Option<String> {
    response
        .headers()
        .get("x-sorane-google-session")
        .and_then(|header| header.to_str().ok())
        .filter(|token| is_sealed_token(token))
        .map(str::to_owned)
}

pub(crate) fn update_session(sent_token: &str, response: &Response) {
    let mut slot = session_slot().lock().unwrap();
    if let Some(session) = slot.as_mut().filter(|session| session.token == sent_token) {
        if let Some(token) = refreshed_token(response) {
            session.token = token;
            let _ = persist(session);
        } else if response.status() == reqwest::StatusCode::UNAUTHORIZED {
            let _ = store_google_session(None);
            *slot = None;
        }
    }
}
