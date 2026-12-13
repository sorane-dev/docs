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
const DRIVE_API: &str = "https://docs.sorane.dev/api/google/drive";
pub(crate) const CHAT_BASE: &str = API;
pub(crate) const CHAT_COMPLETIONS_URL: &str = "https://docs.sorane.dev/api/google/mobile/chat/completions";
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

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn desktop_session_path() -> Option<std::path::PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .or_else(|| std::env::var_os("USERPROFILE"))
                .map(|h| std::path::PathBuf::from(h).join(".config"))
        })?;
    Some(base.join("sorane-docs").join("google-session.json"))
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn load_google_session() -> Option<String> {
    let path = desktop_session_path()?;
    std::fs::read_to_string(path).ok()
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn store_google_session(value: Option<&str>) -> bool {
    let Some(path) = desktop_session_path() else {
        return false;
    };
    match value {
        None => {
            if path.exists() {
                std::fs::remove_file(&path).is_ok()
            } else {
                true
            }
        }
        Some(raw) => {
            if let Some(parent) = path.parent()
                && std::fs::create_dir_all(parent).is_err()
            {
                return false;
            }
            if std::fs::write(&path, raw.as_bytes()).is_err() {
                return false;
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
            }
            true
        }
    }
}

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

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        let listener = std::net::TcpListener::bind("127.0.0.1:0")
            .map_err(|e| format!("Google ログイン用ループバック待受の起動に失敗しました: {e}"))?;
        let port = listener
            .local_addr()
            .map_err(|e| format!("ループバックポート取得に失敗しました: {e}"))?
            .port();
        url.query_pairs_mut()
            .append_pair("loopback_port", &port.to_string());
        std::thread::spawn(move || {
            use std::io::{Read as _, Write as _};
            if let Ok((mut stream, _)) = listener.accept() {
                let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                let mut buf = [0u8; 8192];
                let n = stream.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let first_line = req.lines().next().unwrap_or("");
                let target = first_line.split_whitespace().nth(1).unwrap_or("/");
                let cb_url = format!("http://127.0.0.1:{port}{target}");
                let ok = complete_callback_url(&cb_url);
                let body = if ok {
                    "<!doctype html><html lang=\"ja\"><meta charset=\"utf-8\"><title>soraneDocs</title><p>Google ログインが完了しました。このタブを閉じて soraneDocs に戻ってください。</p></html>"
                } else {
                    "<!doctype html><html lang=\"ja\"><meta charset=\"utf-8\"><title>soraneDocs</title><p>Google ログインのコールバック処理に失敗しました。</p></html>"
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.flush();
            }
        });
    }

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

fn complete_callback_url(raw: &str) -> bool {
    let Ok(url) = Url::parse(raw) else {
        return false;
    };
    let is_mobile_cb = url.scheme() == "dev.sorane.docs"
        && url.host_str() == Some("google-oauth")
        && url.path() == "/callback"
        && url.port().is_none();
    let is_loopback_cb = url.scheme() == "http"
        && url.host_str() == Some("127.0.0.1")
        && url.path() == "/callback"
        && url.port().is_some();
    if (!is_mobile_cb && !is_loopback_cb)
        || !url.username().is_empty()
        || url.password().is_some()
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

/// Called by the native URL dispatcher before treating incoming URLs as documents.
pub fn receive_callback(raw: &str) -> bool {
    let Ok(url) = Url::parse(raw) else {
        return false;
    };
    if url.scheme() != "dev.sorane.docs" || url.host_str() != Some("google-oauth") {
        return false;
    }
    complete_callback_url(raw)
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

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct DriveFileEntry {
    pub id: String,
    pub name: String,
    #[serde(default, rename = "mimeType")]
    pub mime_type: String,
    #[serde(default, rename = "modifiedTime")]
    pub modified_time: String,
    #[serde(default)]
    pub size: Option<String>,
}

fn active_bearer_token() -> Result<String, String> {
    session_slot()
        .lock()
        .unwrap()
        .as_ref()
        .map(|s| s.token.clone())
        .ok_or_else(|| "Google アカウントでログインしてください。".to_string())
}

pub fn drive_init_vault(folder_name: Option<&str>) -> Result<String, String> {
    let token = active_bearer_token()?;
    let client = http_client(Duration::from_secs(30))?;
    let body = serde_json::json!({
        "folder_name": folder_name.unwrap_or("Sorane Docs Vault"),
    });
    let res = client
        .post(format!("{DRIVE_API}/vault/init"))
        .bearer_auth(&token)
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .body(body.to_string())
        .send()
        .map_err(|e| format!("Google Drive Vault の初期化に失敗しました: {e}"))?;
    update_session(&token, &res);
    if !res.status().is_success() {
        return Err(response_error(res));
    }
    let val: serde_json::Value = serde_json::from_reader(res)
        .map_err(|e| format!("Google Drive 応答の解析に失敗しました: {e}"))?;
    val.get("folder_id")
        .and_then(|v| v.as_str())
        .map(str::to_owned)
        .ok_or_else(|| "folder_id が取得できませんでした。".to_string())
}

pub fn drive_list_files(folder_id: Option<&str>) -> Result<Vec<DriveFileEntry>, String> {
    let token = active_bearer_token()?;
    let client = http_client(Duration::from_secs(30))?;
    let mut url = Url::parse(&format!("{DRIVE_API}/files")).expect("fixed Drive URL");
    if let Some(fid) = folder_id.filter(|s| !s.is_empty()) {
        url.query_pairs_mut().append_pair("folder_id", fid);
    }
    let res = client
        .get(url)
        .bearer_auth(&token)
        .send()
        .map_err(|e| format!("Google Drive ファイル一覧の取得に失敗しました: {e}"))?;
    update_session(&token, &res);
    if !res.status().is_success() {
        return Err(response_error(res));
    }
    let val: serde_json::Value = serde_json::from_reader(res)
        .map_err(|e| format!("Google Drive 一覧 JSON の解析に失敗しました: {e}"))?;
    let files = val
        .get("files")
        .cloned()
        .unwrap_or_else(|| serde_json::Value::Array(Vec::new()));
    serde_json::from_value(files)
        .map_err(|e| format!("Google Drive ファイル一覧の変換に失敗しました: {e}"))
}

pub fn drive_read_file(file_id: &str) -> Result<Vec<u8>, String> {
    let token = active_bearer_token()?;
    let client = http_client(Duration::from_secs(60))?;
    let mut url = Url::parse(&format!("{DRIVE_API}/file")).expect("fixed Drive URL");
    url.query_pairs_mut().append_pair("id", file_id);
    let res = client
        .get(url)
        .bearer_auth(&token)
        .send()
        .map_err(|e| format!("Google Drive ファイルの読み込みに失敗しました: {e}"))?;
    update_session(&token, &res);
    if !res.status().is_success() {
        return Err(response_error(res));
    }
    res.bytes()
        .map(|b| b.to_vec())
        .map_err(|e| format!("Google Drive ファイルの受信に失敗しました: {e}"))
}

pub fn drive_save_file(
    name: &str,
    bytes: Vec<u8>,
    file_id: Option<&str>,
    folder_id: Option<&str>,
) -> Result<DriveFileEntry, String> {
    let token = active_bearer_token()?;
    let client = http_client(Duration::from_secs(60))?;
    let mut url = Url::parse(&format!("{DRIVE_API}/file")).expect("fixed Drive URL");
    {
        let mut q = url.query_pairs_mut();
        q.append_pair("name", name);
        if let Some(id) = file_id.filter(|s| !s.is_empty()) {
            q.append_pair("id", id);
        }
        if let Some(fid) = folder_id.filter(|s| !s.is_empty()) {
            q.append_pair("folder_id", fid);
        }
    }
    let res = client
        .put(url)
        .bearer_auth(&token)
        .body(bytes)
        .send()
        .map_err(|e| format!("Google Drive への保存に失敗しました: {e}"))?;
    update_session(&token, &res);
    if !res.status().is_success() {
        return Err(response_error(res));
    }
    serde_json::from_reader(res)
        .map_err(|e| format!("Google Drive 保存応答の解析に失敗しました: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn complete_callback_url_accepts_loopback_and_mobile_callbacks() {
        assert!(!complete_callback_url("https://evil.example/callback?challenge=abc"));
        assert!(!complete_callback_url("http://127.0.0.1/callback?challenge=abc"));
        assert!(complete_callback_url("http://127.0.0.1:43210/callback?challenge=nope"));
        assert!(receive_callback("dev.sorane.docs://google-oauth/callback?challenge=nope"));
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    #[test]
    fn begin_login_desktop_uses_loopback_and_receives_callback() {
        use std::io::{Read as _, Write as _};

        let mut login = begin_login().expect("begin_login should succeed");
        let port: u16 = login
            .url
            .query_pairs()
            .find_map(|(k, v)| (k == "loopback_port").then(|| v.parse().ok()).flatten())
            .expect("desktop login URL should include loopback_port");

        let ticket = "0123456789abcdef.sealed_payload";
        let mut stream =
            std::net::TcpStream::connect(("127.0.0.1", port)).expect("connect loopback");
        let req = format!(
            "GET /callback?challenge={}&ticket={} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\n\r\n",
            login.challenge, ticket, port
        );
        stream.write_all(req.as_bytes()).expect("write request");
        let mut resp = String::new();
        stream.read_to_string(&mut resp).expect("read response");
        assert!(resp.starts_with("HTTP/1.1 200 OK"));
        assert!(resp.contains("Google ログインが完了しました"));

        let received = login
            .callback
            .try_recv()
            .expect("callback channel should not be closed")
            .expect("callback result should arrive");
        assert_eq!(received.as_deref(), Ok(ticket));
    }
}
