// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Assistant API client with SSE streaming and tool calling.

#[cfg(not(target_family = "wasm"))]
#[path = "ai_bedrock.rs"]
mod bedrock;

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const SETTING_BASE_URL: &str = "ai.base_url";
pub const SETTING_MODEL: &str = "ai.model";
pub const SETTING_API_KEY: &str = "ai.api_key";
pub const SETTING_PROVIDER: &str = "ai.provider";
pub const SETTING_COPILOT_TOKEN: &str = "ai.copilot_token";
pub const SETTING_BEDROCK_PROFILE: &str = "ai.bedrock_profile";
pub const SETTING_BEDROCK_REGION: &str = "ai.bedrock_region";
pub const SETTING_BEDROCK_MODEL: &str = "ai.bedrock_model";

pub fn load_saved_copilot_token() -> String {
    crate::settings::get(SETTING_COPILOT_TOKEN)
        .unwrap_or_default()
        .trim()
        .to_string()
}

pub fn save_copilot_token(token: &str) {
    let trimmed = token.trim();
    if trimmed.is_empty() {
        crate::settings::remove(SETTING_COPILOT_TOKEN);
    } else {
        crate::settings::set(SETTING_COPILOT_TOKEN, trimmed);
    }
}

const GEMINI_BASE_URL: &str = "https://generativelanguage.googleapis.com/v1beta/openai";
const ANTHROPIC_BASE_URL: &str = "https://api.anthropic.com/v1";

pub const DEFAULT_BASE_URL: &str = "https://api.openai.com/v1";
pub const DEFAULT_MODEL: &str = "gpt-6.1-terra";

/// Provider selection for Web (WASM) assistant and inline completion.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BrowserProvider {
    GitHubCopilot,
    GoogleGeminiOAuth,
    OpenAi,
    Gemini,
    Anthropic,
}

impl BrowserProvider {
    pub const ALL: [Self; 5] = [
        Self::GitHubCopilot,
        Self::GoogleGeminiOAuth,
        Self::OpenAi,
        Self::Gemini,
        Self::Anthropic,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::GitHubCopilot => "github-copilot",
            Self::GoogleGeminiOAuth => "google-gemini-oauth",
            Self::OpenAi => "openai",
            Self::Gemini => "gemini",
            Self::Anthropic => "anthropic",
        }
    }

    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "google-gemini-oauth" | "google-oauth" | "google" => Self::GoogleGeminiOAuth,
            "openai" | "custom" => Self::OpenAi,
            "gemini" => Self::Gemini,
            "anthropic" | "claude" => Self::Anthropic,
            _ => Self::GitHubCopilot,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::GitHubCopilot => "GitHub Copilot（ログイン済み）",
            Self::GoogleGeminiOAuth => "Google Gemini（ログイン済み）",
            Self::OpenAi => "OpenAI 互換 API",
            Self::Gemini => "Google Gemini API（API キー）",
            Self::Anthropic => "Claude (Anthropic API)",
        }
    }

    pub fn default_base_url(self) -> &'static str {
        match self {
            Self::GitHubCopilot | Self::GoogleGeminiOAuth => "",
            Self::OpenAi => DEFAULT_BASE_URL,
            Self::Gemini => GEMINI_BASE_URL,
            Self::Anthropic => ANTHROPIC_BASE_URL,
        }
    }

    pub fn load() -> Self {
        crate::settings::get(SETTING_PROVIDER)
            .map(|raw| Self::parse(&raw))
            .unwrap_or(Self::GitHubCopilot)
    }

    pub fn save(self) {
        crate::settings::set(SETTING_PROVIDER, self.as_str());
    }
}

/// Local configuration for the OpenAI-compatible endpoint.
#[derive(Clone, PartialEq, Eq)]
pub struct AiConfig {
    pub base_url: String,
    pub model: String,
    pub api_key: String,
}

impl AiConfig {
    #[cfg(target_family = "wasm")]
    pub fn load() -> Self {
        let mut config = Self::load_saved();
        if config.base_url.is_empty() {
            config.base_url = DEFAULT_BASE_URL.to_string();
        }
        if config.model.is_empty() {
            config.model = DEFAULT_MODEL.to_string();
        }
        config
    }

    /// Load only saved values for editing. Environment credentials never enter the form.
    pub fn load_saved() -> Self {
        let get = |key| {
            crate::settings::get(key)
                .unwrap_or_default()
                .trim()
                .to_string()
        };
        Self {
            base_url: get(SETTING_BASE_URL).trim_end_matches('/').to_string(),
            model: get(SETTING_MODEL),
            api_key: get(SETTING_API_KEY),
        }
    }

    /// Persist configuration into `settings.txt`.
    pub fn save(&self) {
        let base = self.base_url.trim().trim_end_matches('/');
        if base.is_empty() {
            crate::settings::remove(SETTING_BASE_URL);
        } else {
            crate::settings::set(SETTING_BASE_URL, base);
        }
        let model = self.model.trim();
        if model.is_empty() {
            crate::settings::remove(SETTING_MODEL);
        } else {
            crate::settings::set(SETTING_MODEL, model);
        }
        let key = self.api_key.trim();
        if key.is_empty() {
            crate::settings::remove(SETTING_API_KEY);
        } else {
            crate::settings::set(SETTING_API_KEY, key);
        }
    }

    pub fn completions_url(&self) -> String {
        let base = self.base_url.trim_end_matches('/');
        if base.ends_with("/chat/completions") {
            base.to_string()
        } else {
            format!("{base}/chat/completions")
        }
    }
}

#[cfg(not(target_family = "wasm"))]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct BedrockProfileConfig {
    pub profile: String,
    pub region: String,
    pub model: String,
}

#[cfg(not(target_family = "wasm"))]
impl BedrockProfileConfig {
    pub fn load_saved() -> Self {
        let get = |key| {
            crate::settings::get(key)
                .unwrap_or_default()
                .trim()
                .to_string()
        };
        Self {
            profile: get(SETTING_BEDROCK_PROFILE),
            region: get(SETTING_BEDROCK_REGION),
            model: get(SETTING_BEDROCK_MODEL),
        }
    }

    pub fn save(&self) {
        let save_or_remove = |key: &str, value: &str| {
            let trimmed = value.trim();
            if trimmed.is_empty() {
                crate::settings::remove(key);
            } else {
                crate::settings::set(key, trimmed);
            }
        };
        save_or_remove(SETTING_BEDROCK_PROFILE, &self.profile);
        save_or_remove(SETTING_BEDROCK_REGION, &self.region);
        save_or_remove(SETTING_BEDROCK_MODEL, &self.model);
    }
}

#[cfg(not(target_family = "wasm"))]
pub(crate) fn migrate_legacy_bedrock_settings() {
    use crate::ai::connection::{self, ApiFormat, Connection, Service, Status};

    let legacy = BedrockProfileConfig::load_saved();
    let profile = legacy.profile.trim().to_string();
    let region_input = legacy.region.trim().to_string();
    let model = legacy.model.trim().to_string();
    if profile.is_empty() && region_input.is_empty() && model.is_empty() {
        return;
    }

    let existing = connection::list();
    let had_selected = connection::selected().is_some();
    let matched_id = existing
        .iter()
        .find(|c| c.service == Service::Bedrock && c.aws_profile.trim() == profile)
        .map(|c| c.id.clone());

    let target_id = if let Some(id) = matched_id {
        id
    } else {
        let region = if !region_input.is_empty() {
            region_input
        } else {
            crate::ai::aws::region_for_profile("", &profile, &crate::ai::aws::SystemSource)
        };
        let base_name = if profile.is_empty() {
            "Amazon Bedrock".to_string()
        } else {
            format!("Amazon Bedrock ({profile})")
        };
        let id = connection::new_id();
        let conn = Connection {
            id: id.clone(),
            name: connection::unique_name(&base_name, None),
            service: Service::Bedrock,
            base_url: connection::bedrock_url(&region),
            env: None,
            status: Status::Untested,
            region,
            aws_profile: profile,
            api_format: ApiFormat::default(),
            reasoning: String::new(),
        };
        connection::save(&conn);
        if !had_selected {
            connection::select(&id);
        }
        id
    };

    if !model.is_empty() && connection::last_model(&target_id).is_empty() {
        connection::set_last_model(&target_id, &model);
    }
    BedrockProfileConfig::default().save();
}

#[cfg(not(target_family = "wasm"))]
fn parse_reasoning_effort(raw: &str) -> Option<&'static str> {
    let trimmed = raw.trim();
    crate::ai::connection::REASONING_EFFORTS
        .iter()
        .copied()
        .find(|effort| effort.eq_ignore_ascii_case(trimmed))
}

#[cfg(not(target_family = "wasm"))]
fn has_explicit_provider_env(env: impl Fn(&str) -> Option<String>) -> bool {
    let nonempty = |name: &str| env(name).is_some_and(|v| !v.trim().is_empty());
    if nonempty("IBIS_AI_PROVIDER") {
        return true;
    }
    if env("CLAUDE_CODE_USE_BEDROCK").is_some_and(|v| v.trim() == "1") {
        return true;
    }
    [
        "IBIS_AI_API_KEY",
        "IBIS_AI_BASE_URL",
        "OPENAI_API_KEY",
        "OPENAI_BASE_URL",
        "ANTHROPIC_API_KEY",
        "AWS_BEARER_TOKEN_BEDROCK",
        "IBIS_BEDROCK_MODEL_ID",
    ]
    .into_iter()
    .any(nonempty)
}

#[cfg(not(target_family = "wasm"))]
fn env_overrides_connection(
    selected: Option<crate::ai::connection::Service>,
    env: impl Fn(&str) -> Option<String>,
) -> bool {
    // A selected Bedrock connection can use Claude Code's environment itself.
    // Keep an explicit soraneDocs provider override authoritative.
    if selected == Some(crate::ai::connection::Service::Bedrock)
        && env("CLAUDE_CODE_USE_BEDROCK").is_some_and(|v| v.trim() == "1")
        && !env("IBIS_AI_PROVIDER").is_some_and(|v| !v.trim().is_empty())
    {
        return false;
    }
    has_explicit_provider_env(env)
}

#[cfg(not(target_family = "wasm"))]
pub(crate) fn has_explicit_provider_env_vars() -> bool {
    env_overrides_connection(crate::ai::connection::selected().map(|conn| conn.service), process_env)
}

#[cfg(not(target_family = "wasm"))]
fn build_responses_url(base_url: &str) -> String {
    let base = base_url.trim().trim_end_matches('/');
    if base.ends_with("/responses") {
        base.to_string()
    } else {
        let base = base.strip_suffix("/chat/completions").unwrap_or(base);
        format!("{base}/responses")
    }
}

#[cfg(not(target_family = "wasm"))]
pub(crate) fn connection_from_upstream(
    conn: &crate::ai::connection::Connection,
) -> Result<NativeConnection, String> {
    use crate::ai::connection::{self, ApiFormat, KeyPlace, Service};

    let display_name = if conn.name.trim().is_empty() {
        conn.service.default_name().to_string()
    } else {
        conn.name.clone()
    };
    let creds = connection::credentials_of(conn).map_err(|var| {
        format!("接続「{display_name}」の環境変数 {var} が設定されていません。")
    })?;
    if conn.env.is_none() && !matches!(conn.service, Service::Compat | Service::Bedrock) {
        if connection::key_place(&conn.id) == KeyPlace::Lost {
            return Err(format!(
                "接続「{display_name}」の API キーを復号できませんでした。設定 > AI から再入力してください。"
            ));
        }
        if creds.key.trim().is_empty() {
            return Err(format!(
                "接続「{display_name}」に API キーが設定されていません。設定 > AI で設定してください。"
            ));
        }
    }

    let mut model = crate::ai::models::model_in_use(conn, &creds.model);
    if model.trim().is_empty() {
        model = conn
            .service
            .builtin_models()
            .first()
            .copied()
            .unwrap_or_default()
            .to_string();
    }
    if model.trim().is_empty() {
        return Err(format!(
            "接続「{display_name}」の使用モデルが選択されていません。モデル欄または設定 > AI で選択してください。"
        ));
    }

    let reasoning = parse_reasoning_effort(&conn.reasoning);
    let mut api_format = conn.api_format;
    let (provider, base_url) = match conn.service {
        Service::OpenAi | Service::Compat => {
            let checked = connection::check_base_url(&conn.base_url).map_err(|_| {
                format!("接続「{display_name}」の接続先 URL が無効です。設定 > AI で確認してください。")
            })?;
            if connection::uses_responses(conn) {
                (Provider::OpenAiResponses, build_responses_url(&checked.url))
            } else {
                (Provider::OpenAi, checked.url)
            }
        }
        Service::Claude => {
            let checked = connection::check_base_url(&conn.base_url).map_err(|_| {
                format!("接続「{display_name}」の接続先 URL が無効です。設定 > AI で確認してください。")
            })?;
            let url = if checked.url.ends_with("/v1") {
                checked.url
            } else {
                format!("{}/v1", checked.url)
            };
            (Provider::Anthropic, url)
        }
        Service::Gemini => {
            let checked = connection::check_base_url(&conn.base_url).map_err(|_| {
                format!("接続「{display_name}」の接続先 URL が無効です。設定 > AI で確認してください。")
            })?;
            let url = if checked.host.eq_ignore_ascii_case("generativelanguage.googleapis.com")
                && !checked.url.contains("/openai")
            {
                GEMINI_BASE_URL.to_string()
            } else {
                checked.url
            };
            api_format = ApiFormat::Chat;
            (Provider::OpenAi, url)
        }
        Service::Bedrock => {
            let aws_profile = conn.aws_profile.trim().to_string();
            let region = crate::ai::aws::resolve_bedrock_region(
                &conn.region,
                &conn.base_url,
                &aws_profile,
                &crate::ai::aws::SystemSource,
            );
            let raw_url = connection::bedrock_endpoint(&conn.base_url, &region);
            let checked = connection::check_base_url(&raw_url).map_err(|_| {
                format!("接続「{display_name}」の接続先 URL が無効です。設定 > AI で確認してください。")
            })?;
            let base_url = checked.url;
            (
                Provider::BedrockConverse {
                    base_url: base_url.clone(),
                    region,
                    aws_profile,
                },
                base_url,
            )
        }
    };

    Ok(NativeConnection {
        provider,
        config: AiConfig {
            base_url,
            model,
            api_key: creds.key,
        },
        display_label: Some(display_name),
        upstream_id: Some(conn.id.clone()),
        api_format,
        reasoning,
    })
}

#[cfg(not(target_family = "wasm"))]
pub(crate) fn preview_connection_summary(
    conn: &crate::ai::connection::Connection,
) -> (String, String, Option<&'static str>) {
    use crate::ai::connection::{self, KeyPlace, Service};

    let label = if conn.name.trim().is_empty() {
        conn.service.default_name().to_string()
    } else {
        conn.name.clone()
    };
    let model = crate::ai::models::model_in_use(conn, &connection::default_model_of(conn));
    let model = if model.trim().is_empty() {
        conn.service
            .builtin_models()
            .first()
            .copied()
            .unwrap_or("（モデル未選択）")
            .to_string()
    } else {
        model
    };
    let warning = if let Some(var) = conn.env {
        (!connection::env_is_set(var)).then_some("環境変数が未設定です。")
    } else if matches!(conn.service, Service::Compat | Service::Bedrock) {
        None
    } else {
        match connection::key_place_known(&conn.id) {
            Some(KeyPlace::Lost) => Some("API キーを復号できません。再入力してください。"),
            Some(KeyPlace::None) => Some("API キーが未設定です。"),
            Some(KeyPlace::Saved | KeyPlace::Session) | None => None,
        }
    };
    (label, model, warning)
}

#[cfg(not(target_family = "wasm"))]
fn bedrock_converse_body(messages: &[ChatMessage], tools: &[ToolDefinition]) -> Value {
    use serde_json::json;

    let mut system = Vec::new();
    let mut out: Vec<Value> = Vec::new();

    for message in messages {
        if message.role == "system" {
            if let Some(text) = message.content.as_deref().filter(|s| !s.trim().is_empty()) {
                system.push(json!({ "text": text }));
            }
            continue;
        }
        if message.role == "tool" {
            let block = json!({
                "toolResult": {
                    "toolUseId": message.tool_call_id.as_deref().unwrap_or(""),
                    "content": [{ "text": message.content.as_deref().unwrap_or("") }],
                }
            });
            if let Some(last) = out.last_mut()
                && last.get("role").and_then(Value::as_str) == Some("user")
                && let Some(content) = last.get_mut("content").and_then(Value::as_array_mut)
            {
                content.push(block);
            } else {
                out.push(json!({ "role": "user", "content": [block] }));
            }
            continue;
        }
        if message.role == "assistant" {
            let mut blocks = Vec::new();
            if let Some(text) = message.content.as_deref().filter(|s| !s.is_empty()) {
                blocks.push(json!({ "text": text }));
            }
            for call in message.tool_calls.iter().flatten() {
                let input = serde_json::from_str::<Value>(&call.function.arguments)
                    .ok()
                    .filter(Value::is_object)
                    .unwrap_or_else(|| json!({}));
                blocks.push(json!({
                    "toolUse": {
                        "toolUseId": call.id,
                        "name": call.function.name,
                        "input": input,
                    }
                }));
            }
            if blocks.is_empty() {
                continue;
            }
            if let Some(last) = out.last_mut()
                && last.get("role").and_then(Value::as_str) == Some("assistant")
                && let Some(content) = last.get_mut("content").and_then(Value::as_array_mut)
            {
                content.extend(blocks);
            } else {
                out.push(json!({ "role": "assistant", "content": blocks }));
            }
            continue;
        }
        if let Some(text) = message.content.as_deref().filter(|s| !s.is_empty()) {
            let block = json!({ "text": text });
            if let Some(last) = out.last_mut()
                && last.get("role").and_then(Value::as_str) == Some("user")
                && let Some(content) = last.get_mut("content").and_then(Value::as_array_mut)
            {
                content.push(block);
            } else {
                out.push(json!({ "role": "user", "content": [block] }));
            }
        }
    }

    let mut body = json!({ "messages": out });
    if !system.is_empty() {
        body["system"] = Value::Array(system);
    }
    if !tools.is_empty() {
        let tool_list: Vec<Value> = tools
            .iter()
            .map(|tool| {
                let schema = crate::ai::chat::claude_tool_schema(tool.function.parameters.clone());
                if tool.function.description.trim().is_empty() {
                    json!({
                        "toolSpec": {
                            "name": tool.function.name,
                            "inputSchema": { "json": schema },
                        }
                    })
                } else {
                    json!({
                        "toolSpec": {
                            "name": tool.function.name,
                            "description": tool.function.description,
                            "inputSchema": { "json": schema },
                        }
                    })
                }
            })
            .collect();
        body["toolConfig"] = json!({ "tools": tool_list });
    }
    body
}

#[cfg(not(target_family = "wasm"))]
async fn stream_bedrock_converse(
    base_url: String,
    region: String,
    aws_profile: String,
    model: String,
    upstream_id: Option<String>,
    body: String,
    on_delta: &mut impl FnMut(&str),
) -> Result<CompletionOutcome, String> {
    stream_bedrock_converse_inner(
        base_url,
        region,
        aws_profile,
        model,
        upstream_id,
        body,
        crate::ai::aws::SystemSource,
        on_delta,
    )
    .await
}

#[cfg(all(test, not(target_family = "wasm")))]
async fn stream_bedrock_converse_with_source<S: crate::ai::aws::AwsSource + Send + 'static>(
    base_url: String,
    region: String,
    aws_profile: String,
    model: String,
    body: String,
    source: S,
    on_delta: &mut impl FnMut(&str),
) -> Result<CompletionOutcome, String> {
    stream_bedrock_converse_inner(
        base_url,
        region,
        aws_profile,
        model,
        None,
        body,
        source,
        on_delta,
    )
    .await
}

#[cfg(not(target_family = "wasm"))]
#[allow(clippy::too_many_arguments)]
async fn stream_bedrock_converse_inner<S: crate::ai::aws::AwsSource + Send + 'static>(
    base_url: String,
    region: String,
    aws_profile: String,
    model: String,
    upstream_id: Option<String>,
    body: String,
    source: S,
    on_delta: &mut impl FnMut(&str),
) -> Result<CompletionOutcome, String> {
    use std::io::Read as _;
    use futures::StreamExt as _;

    let initial_model = model.trim().to_string();
    if initial_model.is_empty() {
        return Err("Bedrock の使用モデルが設定されていません。".into());
    }
    let checked = crate::ai::connection::check_base_url(&base_url)
        .map_err(|_| "Bedrock のエンドポイント URL が無効です。".to_string())?;
    let (tx, mut rx) =
        futures::channel::mpsc::unbounded::<Result<Option<crate::ai::chat::Piece>, String>>();

    std::thread::spawn(move || {
        let result = (|| -> Result<(), String> {
            use crate::ai::aws::{self, CredentialsError};

            let region = aws::resolve_bedrock_region(&region, &checked.url, &aws_profile, &source);
            if crate::ai::connection::is_bedrock_control_plane_host(&checked.host) {
                return Err(format!(
                    "Bedrock のエンドポイント URL が管理用エンドポイントです（{}）。空欄にするか {} を使用してください。",
                    checked.url,
                    crate::ai::connection::bedrock_url(&region),
                ));
            }
            enum OpenStream {
                Ok(reqwest::blocking::Response),
                Http(u16, String),
            }
            let open_once = |candidate: &str| -> Result<OpenStream, String> {
                let request = aws::bedrock_request(
                    &checked,
                    candidate,
                    "converse-stream",
                    &region,
                    &aws_profile,
                    body.clone(),
                    true,
                    crate::clock::unix_millis() / 1000,
                    &source,
                )
                .map_err(|err| match err {
                    CredentialsError::SsoLoginNeeded(p) => format!(
                        "AWS SSO セッションの有効期限が切れています（プロファイル: {p}）。設定 > AI から AWS SSO にサインインしてください。"
                    ),
                    CredentialsError::NotFound(p) => format!(
                        "AWS プロファイル（{p}）の認証情報を取得できませんでした。設定 > AI または ~/.aws/credentials / ~/.aws/config を確認してください。"
                    ),
                    CredentialsError::Network(msg) => {
                        format!("AWS 認証情報の取得中に通信エラーが発生しました: {msg}")
                    }
                })?;
                let mut response = aws::open_stream(&request).map_err(|err| {
                    if err.detail.is_empty() {
                        format!("Bedrock API エラー ({})", err.summary)
                    } else {
                        format!("Bedrock API エラー: {}", err.detail)
                    }
                })?;
                let status = response.status().as_u16();
                if (200..300).contains(&status) {
                    return Ok(OpenStream::Ok(response));
                }
                let mut raw = Vec::new();
                let mut chunk = [0u8; 4096];
                loop {
                    match response.read(&mut chunk) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            let take = (65_536usize.saturating_sub(raw.len())).min(n);
                            raw.extend_from_slice(&chunk[..take]);
                            if raw.len() >= 65_536 {
                                break;
                            }
                        }
                    }
                }
                let text = String::from_utf8_lossy(&raw).into_owned();
                Ok(OpenStream::Http(status, text))
            };

            let mut active_model = initial_model.clone();
            let mut response = match open_once(&active_model)? {
                OpenStream::Ok(resp) => resp,
                OpenStream::Http(status, text) => {
                    let profile_required = aws::is_bedrock_inference_profile_required(status as u32, &text);
                    let global_retry = aws::is_bedrock_global_profile_retry(&initial_model, status as u32, &text);
                    if profile_required || global_retry {
                        let catalog = crate::ai::client::discover_bedrock_profile_summaries_with_source(
                            &checked.url,
                            &region,
                            &aws_profile,
                            10,
                            &source,
                        );
                        let candidates = crate::ai::connection::bedrock_inference_profile_candidates_from_catalog(
                            &initial_model,
                            &region,
                            &catalog,
                        );
                        let mut found = None;
                        let mut cand_errors = Vec::new();
                        for cand in candidates {
                            match open_once(&cand)? {
                                OpenStream::Ok(resp) => {
                                    active_model = cand;
                                    found = Some(resp);
                                    break;
                                }
                                OpenStream::Http(s, b) => {
                                    cand_errors.push(format!("{cand}: {}", bedrock::format_bedrock_http_error(s, &b)));
                                }
                            }
                        }
                        match found {
                            Some(resp) => resp,
                            None if !cand_errors.is_empty() && profile_required => {
                                return Err(cand_errors.join(" / "));
                            }
                            None if !cand_errors.is_empty() => {
                                return Err(format!(
                                    "{initial_model}: {} ({})",
                                    bedrock::format_bedrock_http_error(status, &text),
                                    cand_errors.join(" / "),
                                ));
                            }
                            None => {
                                return Err(format!(
                                    "{initial_model}: {}",
                                    bedrock::format_bedrock_http_error(status, &text)
                                ));
                            }
                        }
                    } else {
                        return Err(format!(
                            "{initial_model}: {}",
                            bedrock::format_bedrock_http_error(status, &text)
                        ));
                    }
                }
            };
            let content_type = response
                .headers()
                .get(reqwest::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
                .to_string();
            let mut frames = Vec::new();
            let mut finished = false;
            let mut chunk = [0u8; 4096];
            loop {
                match response.read(&mut chunk) {
                    Ok(0) => break,
                    Err(err) => {
                        if finished {
                            break;
                        }
                        return Err(format!("Bedrock の応答受信中にエラーが発生しました: {err}"));
                    }
                    Ok(n) => {
                        frames.extend_from_slice(&chunk[..n]);
                        for frame in aws::take_frames(&mut frames) {
                            for piece in aws::converse_pieces(&frame) {
                                if matches!(piece, crate::ai::chat::Piece::Done) {
                                    finished = true;
                                }
                                if tx.unbounded_send(Ok(Some(piece))).is_err() {
                                    return Ok(());
                                }
                            }
                        }
                    }
                }
            }
            if !finished {
                if let Some(coral) = (!frames.is_empty())
                    .then(|| aws::parse_bedrock_coral_error(&String::from_utf8_lossy(&frames)))
                    .flatten()
                {
                    return Err(format!(
                        "Bedrock Converse エラー: {coral}（エンドポイント URL を空欄にするか {} を使用してください）",
                        crate::ai::connection::bedrock_url(&region),
                    ));
                }
                if !frames.is_empty() {
                    let ct = if content_type.is_empty() { "unknown content-type" } else { content_type.as_str() };
                    let preview: String = String::from_utf8_lossy(&frames).trim().chars().take(160).collect();
                    return Err(if preview.is_empty() {
                        format!("Bedrock Converse ストリームが完了前に終了しました（{ct}、未解析 {} バイト）。", frames.len())
                    } else {
                        format!("Bedrock Converse ストリームが完了前に終了しました（{ct}、未解析 {} バイト）: {preview}", frames.len())
                    });
                }
                return Err("Bedrock Converse ストリームが完了前に終了しました。".into());
            }
            if active_model != initial_model
                && let Some(id) = upstream_id.as_deref()
            {
                crate::ai::connection::set_last_model(id, &active_model);
            }
            Ok(())
        })();
        let _ = tx.unbounded_send(result.map(|()| None));
    });

    let mut outcome = CompletionOutcome::default();
    while let Some(item) = rx.next().await {
        match item? {
            None => break,
            Some(crate::ai::chat::Piece::Text(delta)) => {
                outcome.content.push_str(&delta);
                on_delta(&delta);
            }
            Some(crate::ai::chat::Piece::Reasoning { .. }) => {}
            Some(crate::ai::chat::Piece::Call {
                index,
                id,
                name,
                args,
                ..
            }) => {
                while outcome.tool_calls.len() <= index {
                    outcome.tool_calls.push(ToolCall {
                        id: String::new(),
                        kind: "function".into(),
                        function: ToolCallFunction {
                            name: String::new(),
                            arguments: String::new(),
                        },
                    });
                }
                let call = &mut outcome.tool_calls[index];
                if let Some(id) = id {
                    call.id = id;
                }
                if let Some(name) = name {
                    call.function.name = name;
                }
                call.function.arguments.push_str(&args);
            }
            Some(crate::ai::chat::Piece::Done) => {
                outcome.received_done = true;
            }
            Some(crate::ai::chat::Piece::Failed(message)) => {
                return Err(message);
            }
        }
    }
    for (n, call) in outcome.tool_calls.iter_mut().enumerate() {
        if call.id.is_empty() {
            call.id = format!("call_{n}");
        }
    }
    outcome.tool_calls.retain(|c| !c.function.name.is_empty());
    if !outcome.received_done && outcome.content.is_empty() && outcome.tool_calls.is_empty() {
        return Err("Bedrock Converse ストリームが完了前に終了しました。".into());
    }
    outcome.finish_reason = Some(
        if outcome.tool_calls.is_empty() {
            "stop"
        } else {
            "tool_calls"
        }
        .into(),
    );
    Ok(outcome)
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ToolCall {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub function: ToolCallFunction,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ToolCallFunction {
    pub name: String,
    pub arguments: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ChatMessage {
    pub role: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_calls: Option<Vec<ToolCall>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    #[serde(skip)]
    responses_output: Vec<Value>,
    #[serde(skip)]
    gemini_parts: Vec<Value>,
    #[serde(skip)]
    gemini_signatures: BTreeMap<String, String>,
}

impl ChatMessage {
    pub(crate) fn context_bytes(&self) -> usize {
        let message = serde_json::to_vec(self).map_or(0, |value| value.len());
        message.saturating_add(self.responses_output.iter().chain(&self.gemini_parts).map(|value| value.to_string().len()).sum())
    }

    pub fn system(content: impl Into<String>) -> Self {
        Self {
            role: "system".to_string(),
            content: Some(content.into()),
            tool_calls: None,
            tool_call_id: None,
            responses_output: Vec::new(),
            gemini_parts: Vec::new(),
            gemini_signatures: BTreeMap::new(),
        }
    }

    pub fn user(content: impl Into<String>) -> Self {
        Self {
            role: "user".to_string(),
            content: Some(content.into()),
            tool_calls: None,
            tool_call_id: None,
            responses_output: Vec::new(),
            gemini_parts: Vec::new(),
            gemini_signatures: BTreeMap::new(),
        }
    }

    pub fn assistant(content: Option<String>, tool_calls: Vec<ToolCall>) -> Self {
        Self {
            role: "assistant".to_string(),
            content,
            tool_calls: if tool_calls.is_empty() {
                None
            } else {
                Some(tool_calls)
            },
            tool_call_id: None,
            responses_output: Vec::new(),
            gemini_parts: Vec::new(),
            gemini_signatures: BTreeMap::new(),
        }
    }

    pub fn tool_result(tool_call_id: impl Into<String>, content: impl Into<String>) -> Self {
        Self {
            role: "tool".to_string(),
            content: Some(content.into()),
            tool_calls: None,
            tool_call_id: Some(tool_call_id.into()),
            responses_output: Vec::new(),
            gemini_parts: Vec::new(),
            gemini_signatures: BTreeMap::new(),
        }
    }
}

// Only the Gemini OAuth bridge accepts native Gemini parts in its chat history.
#[cfg(any(target_family = "wasm", target_os = "android", target_os = "ios", test))]
fn gemini_chat_messages(messages: &[ChatMessage]) -> Vec<Value> {
    messages.iter().map(|message| {
        let mut json = serde_json::json!(message);
        if !message.gemini_parts.is_empty() {
            json["gemini_parts"] = serde_json::json!(message.gemini_parts);
        }
        json
    }).collect()
}

fn gemini_compatible_messages(messages: &[ChatMessage]) -> Vec<Value> {
    messages.iter().map(|message| {
        let mut json = serde_json::json!(message);
        if !message.gemini_signatures.is_empty()
            && let Some(calls) = json.get_mut("tool_calls").and_then(Value::as_array_mut)
        {
            for call in calls {
                if let Some(signature) = call["id"].as_str().and_then(|id| message.gemini_signatures.get(id)) {
                    call["extra_content"] = serde_json::json!({ "google": { "thought_signature": signature } });
                }
            }
        }
        json
    }).collect()
}

#[derive(Clone, Debug, Serialize)]
pub struct ToolDefinition {
    #[serde(rename = "type")]
    pub kind: &'static str,
    pub function: ToolFunctionDef,
}

#[derive(Clone, Debug, Serialize)]
pub struct ToolFunctionDef {
    pub name: String,
    pub description: String,
    pub parameters: Value,
}

#[derive(Clone, Debug, Default)]
pub struct CompletionOutcome {
    pub content: String,
    pub tool_calls: Vec<ToolCall>,
    pub finish_reason: Option<String>,
    pub received_done: bool,
    responses_output: Vec<Value>,
    gemini_parts: Vec<Value>,
    gemini_signatures: BTreeMap<String, String>,
}

impl CompletionOutcome {
    pub fn assistant_message(&self) -> ChatMessage {
        let content = (!self.content.is_empty()).then(|| self.content.clone());
        let mut message = ChatMessage::assistant(content, self.tool_calls.clone());
        message.responses_output = self.responses_output.clone();
        message.gemini_parts = self.gemini_parts.clone();
        message.gemini_signatures = self.gemini_signatures.clone();
        message
    }
}

#[derive(Default)]
struct PartialToolCall {
    id: String,
    name: String,
    arguments: String,
    gemini_signature: Option<String>,
}

/// Incremental parser for OpenAI-compatible SSE `data: ...` lines.
#[derive(Default)]
pub struct SseStreamParser {
    content: String,
    tool_calls: BTreeMap<usize, PartialToolCall>,
    finish_reason: Option<String>,
    received_done: bool,
    gemini_parts: Vec<Value>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SseEvent {
    TextDelta(String),
    Done,
}

#[derive(Deserialize)]
struct StreamChunk {
    choices: Vec<StreamChoice>,
}

#[derive(Deserialize)]
struct StreamChoice {
    delta: StreamDelta,
    finish_reason: Option<String>,
}

#[derive(Deserialize)]
struct StreamDelta {
    content: Option<String>,
    tool_calls: Option<Vec<StreamToolCallDelta>>,
    #[serde(default)]
    gemini_parts: Vec<Value>,
}

#[derive(Deserialize)]
struct StreamToolCallDelta {
    index: Option<usize>,
    id: Option<String>,
    function: Option<StreamToolFunctionDelta>,
    extra_content: Option<Value>,
}

#[derive(Deserialize)]
struct StreamToolFunctionDelta {
    name: Option<String>,
    arguments: Option<String>,
}

#[derive(Deserialize)]
struct ErrorEnvelope {
    error: Option<ErrorDetail>,
}

#[derive(Deserialize)]
struct ErrorDetail {
    message: Option<String>,
}

impl SseStreamParser {
    /// Feed one line from an SSE stream. Returns `Some(SseEvent)` when text arrives or `[DONE]` is seen.
    pub fn feed_line(&mut self, raw_line: &str) -> Result<Option<SseEvent>, String> {
        let line = raw_line.trim_end_matches(&['\r', '\n'][..]).trim();
        if line.is_empty() || line.starts_with(':') {
            return Ok(None);
        }
        let Some(data) = line.strip_prefix("data:") else {
            return Ok(None);
        };
        let data = data.trim();
        if data == "[DONE]" {
            self.received_done = true;
            return Ok(Some(SseEvent::Done));
        }
        if let Ok(err) = serde_json::from_str::<ErrorEnvelope>(data) {
            if let Some(detail) = err.error {
                return Err(detail.message.unwrap_or_else(|| "API error".to_string()));
            }
        }
        let chunk: StreamChunk = serde_json::from_str(data)
            .map_err(|e| format!("failed to parse SSE chunk: {e}"))?;
        let mut text_out = String::new();
        for choice in chunk.choices {
            self.gemini_parts.extend(choice.delta.gemini_parts);
            if let Some(reason) = choice.finish_reason {
                self.finish_reason = Some(reason);
            }
            if let Some(text) = choice.delta.content {
                if !text.is_empty() {
                    self.content.push_str(&text);
                    text_out.push_str(&text);
                }
            }
            if let Some(deltas) = choice.delta.tool_calls {
                for delta in deltas {
                    let idx = delta.index.unwrap_or(0);
                    let entry = self.tool_calls.entry(idx).or_default();
                    if let Some(id) = delta.id {
                        entry.id.push_str(&id);
                    }
                    if let Some(signature) = delta.extra_content.as_ref()
                        .and_then(|extra| extra.pointer("/google/thought_signature"))
                        .and_then(Value::as_str)
                    {
                        entry.gemini_signature = Some(signature.to_string());
                    }
                    if let Some(func) = delta.function {
                        if let Some(name) = func.name {
                            entry.name.push_str(&name);
                        }
                        if let Some(args) = func.arguments {
                            entry.arguments.push_str(&args);
                        }
                    }
                }
            }
        }
        if text_out.is_empty() {
            Ok(None)
        } else {
            Ok(Some(SseEvent::TextDelta(text_out)))
        }
    }

    pub fn into_outcome(self) -> CompletionOutcome {
        let mut gemini_signatures = BTreeMap::new();
        let tool_calls = self
            .tool_calls
            .into_values()
            .filter(|tc| !tc.name.is_empty())
            .enumerate()
            .map(|(i, tc)| {
                let id = if tc.id.is_empty() { format!("call_{i}") } else { tc.id };
                if let Some(signature) = tc.gemini_signature {
                    gemini_signatures.insert(id.clone(), signature);
                }
                ToolCall {
                    id,
                    kind: "function".to_string(),
                    function: ToolCallFunction {
                        name: tc.name,
                        arguments: if tc.arguments.is_empty() { "{}".to_string() } else { tc.arguments },
                    },
                }
            })
            .collect();
        CompletionOutcome {
            content: self.content,
            tool_calls,
            finish_reason: self.finish_reason,
            received_done: self.received_done,
            responses_output: Vec::new(),
            gemini_parts: self.gemini_parts,
            gemini_signatures,
        }
    }
}

#[derive(Serialize)]
struct ChatCompletionRequest<'a> {
    model: &'a str,
    messages: &'a [ChatMessage],
    #[serde(skip_serializing_if = "Vec::is_empty")]
    tools: Vec<ToolDefinition>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning_effort: Option<&'static str>,
    stream: bool,
}

fn default_reasoning_effort(model: &str, has_tools: bool) -> Option<&'static str> {
    if !has_tools {
        return None;
    }
    let lower = model.trim().to_ascii_lowercase();
    if lower.starts_with("gpt-5") || lower.starts_with("gpt-6") {
        Some("none")
    } else {
        None
    }
}

#[cfg(not(target_family = "wasm"))]
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ConnectionChoice {
    Auto,
    #[cfg(target_os = "android")]
    OnDevice,
    GoogleOAuth,
    GitHubCopilot,
    OpenAi,
    Claude,
    Gemini,
    BedrockKey,
    BedrockProfile,
}

#[cfg(not(target_family = "wasm"))]
impl ConnectionChoice {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Auto => "自動選択",
            #[cfg(target_os = "android")]
            Self::OnDevice => "端末内モデル",
            Self::GoogleOAuth => "Google Gemini",
            Self::GitHubCopilot => "GitHub Copilot（ログイン済み）",
            Self::OpenAi => "OpenAI 互換 API",
            Self::Claude => "Claude API（環境変数）",
            Self::Gemini => "Google Gemini（環境変数）",
            Self::BedrockKey => "Amazon Bedrock（API キー）",
            Self::BedrockProfile => "Amazon Bedrock（AWS プロファイル）",
        }
    }

    fn resolve(
        self,
        saved: &AiConfig,
        env: impl Fn(&str) -> Option<String>,
    ) -> Result<NativeConnection, String> {
        #[cfg(target_os = "android")]
        if self == Self::OnDevice {
            return Err("端末内モデルはチャットから利用できます。".into());
        }
        if matches!(self, Self::Auto | Self::GoogleOAuth) {
            if let Some((id, model)) = crate::mobile_google::connection() {
                return Ok(NativeConnection::plain(
                    Provider::OpenAi,
                    AiConfig {
                        base_url: crate::mobile_google::CHAT_BASE.into(),
                        model,
                        api_key: id,
                    },
                ));
            }
            if self == Self::GoogleOAuth {
                return Err("Google でログインしてください。".into());
            }
        }
        if self == Self::GitHubCopilot {
            #[cfg(target_os = "android")]
            let token = load_sorane_copilot_session_token();
            #[cfg(not(target_os = "android"))]
            let token = load_github_copilot_token();
            #[cfg(target_os = "android")]
            let token = token.ok_or("モデル選択から GitHub にログインしてください。")?;
            #[cfg(not(target_os = "android"))]
            let token = token.ok_or("GitHub にログインするか、設定欄に Copilot Requests (Read-only) 権限付きの Fine-grained PAT (github_pat_...) を入力してください。")?;
            return Ok(NativeConnection::plain(
                Provider::GitHubCopilot {
                    github_token: token,
                    resolved: false,
                },
                AiConfig {
                    base_url: sorane_github::GITHUB_COPILOT_API_BASE_URL.to_string(),
                    model: saved.model.trim().to_string(),
                    api_key: String::new(),
                },
            ));
        }
        let bedrock_saved = if self == Self::BedrockProfile {
            BedrockProfileConfig::load_saved()
        } else {
            BedrockProfileConfig::default()
        };
        let (provider, config) = Provider::resolve_with_bedrock(saved, &bedrock_saved, |name| match (self, name) {
            (Self::OpenAi, "IBIS_AI_PROVIDER") => Some("openai".into()),
            (Self::Claude, "IBIS_AI_PROVIDER") => Some("anthropic".into()),
            (Self::Gemini, "IBIS_AI_PROVIDER") => Some("gemini".into()),
            (Self::BedrockKey | Self::BedrockProfile, "IBIS_AI_PROVIDER") => Some("bedrock".into()),
            (Self::BedrockProfile, "AWS_BEARER_TOKEN_BEDROCK") => None,
            _ => env(name),
        })?;
        if self == Self::Auto
            && provider == Provider::OpenAi
            && config.base_url == DEFAULT_BASE_URL
            && config.api_key.is_empty()
            && let Some(token) = load_github_copilot_token()
        {
            return Ok(NativeConnection::plain(
                Provider::GitHubCopilot {
                    github_token: token,
                    resolved: false,
                },
                AiConfig {
                    base_url: sorane_github::GITHUB_COPILOT_API_BASE_URL.to_string(),
                    model: saved.model.trim().to_string(),
                    api_key: String::new(),
                },
            ));
        }
        if self == Self::BedrockKey && provider != Provider::Bedrock {
            return Err("AWS_BEARER_TOKEN_BEDROCK を設定してください。".into());
        }
        Ok(NativeConnection::plain(provider, config))
    }

    pub(crate) fn load(self) -> Result<NativeConnection, String> {
        #[cfg(not(target_os = "android"))]
        if self == Self::Auto
            && let Some(conn) = crate::ai::connection::selected()
            && !env_overrides_connection(Some(conn.service), process_env)
        {
            return connection_from_upstream(&conn);
        }
        self.resolve(&AiConfig::load_saved(), process_env)
    }
}

#[cfg(not(target_family = "wasm"))]
#[derive(Clone, Copy, PartialEq, Eq)]
enum CopilotTokenSource {
    Env,
    SavedPat,
    SoraneCopilotSession,
    LocalCopilotConfig,
    GitHubAppSession,
}

#[cfg(not(target_family = "wasm"))]
fn sorane_copilot_session_path() -> Option<std::path::PathBuf> {
    Some(
        crate::app_data::base()?
            .join("ibisOffice")
            .join("sorane-copilot-session.json"),
    )
}

#[cfg(not(target_family = "wasm"))]
fn load_sorane_copilot_session_token() -> Option<String> {
    let path = sorane_copilot_session_path()?;
    let raw = std::fs::read_to_string(path).ok()?;
    let parsed: Value = serde_json::from_str(&raw).ok()?;
    parsed
        .get("oauth_token")
        .or_else(|| parsed.get("access_token"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

#[cfg(target_os = "android")]
pub(crate) fn has_copilot_session() -> bool {
    load_sorane_copilot_session_token().is_some()
}

#[cfg(not(target_family = "wasm"))]
pub(crate) fn save_sorane_copilot_session_token(token: &str) -> Result<(), String> {
    let trimmed = token.trim();
    if trimmed.is_empty() {
        return Err("空のトークンは保存できません。".into());
    }
    let path = sorane_copilot_session_path()
        .ok_or_else(|| "アプリデータディレクトリを取得できませんでした。".to_string())?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("ディレクトリ作成に失敗しました: {e}"))?;
    }
    let payload = serde_json::json!({
        "oauth_token": trimmed,
        "client_id": copilot_oauth_client_id(),
    })
    .to_string();
    std::fs::write(&path, payload)
        .map_err(|e| format!("Copilot セッションの保存に失敗しました: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

#[cfg(not(target_family = "wasm"))]
pub(crate) fn clear_sorane_copilot_session_token() -> Result<(), String> {
    let path = sorane_copilot_session_path()
        .ok_or_else(|| "アプリデータディレクトリを取得できませんでした。".to_string())?;
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!("Copilot セッションを削除できませんでした: {error}")),
    }
}

#[cfg(not(target_family = "wasm"))]
fn load_local_copilot_oauth_token() -> Option<String> {
    let mut dirs = Vec::new();
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME")
        && !xdg.trim().is_empty()
    {
        dirs.push(std::path::PathBuf::from(xdg).join("github-copilot"));
    }
    if let Ok(home) = std::env::var("HOME")
        && !home.trim().is_empty()
    {
        dirs.push(std::path::PathBuf::from(home).join(".config").join("github-copilot"));
    }
    if let Ok(local_app_data) = std::env::var("LOCALAPPDATA")
        && !local_app_data.trim().is_empty()
    {
        dirs.push(std::path::PathBuf::from(local_app_data).join("github-copilot"));
    }
    for dir in dirs {
        for filename in ["apps.json", "hosts.json"] {
            let path = dir.join(filename);
            if let Ok(raw) = std::fs::read_to_string(&path)
                && let Some(token) = sorane_github::parse_copilot_apps_json(&raw)
            {
                return Some(token);
            }
        }
    }
    None
}

#[cfg(not(target_family = "wasm"))]
fn resolve_github_copilot_token() -> Option<(String, CopilotTokenSource)> {
    if let Ok(env_tok) = std::env::var("GITHUB_COPILOT_TOKEN") {
        let trimmed = env_tok.trim();
        if !trimmed.is_empty() {
            return Some((trimmed.to_string(), CopilotTokenSource::Env));
        }
    }
    let saved = load_saved_copilot_token();
    if !saved.is_empty() {
        return Some((saved, CopilotTokenSource::SavedPat));
    }
    if let Some(tok) = load_sorane_copilot_session_token() {
        return Some((tok, CopilotTokenSource::SoraneCopilotSession));
    }
    if let Some(tok) = load_local_copilot_oauth_token() {
        return Some((tok, CopilotTokenSource::LocalCopilotConfig));
    }
    load_github_session_token().map(|tok| (tok, CopilotTokenSource::GitHubAppSession))
}

#[cfg(not(target_family = "wasm"))]
fn load_github_copilot_token() -> Option<String> {
    resolve_github_copilot_token().map(|(tok, _)| tok)
}

#[cfg(not(any(target_family = "wasm", target_os = "android")))]
pub(crate) fn copilot_token_source_label() -> Option<&'static str> {
    resolve_github_copilot_token().map(|(_, src)| match src {
        CopilotTokenSource::Env => "環境変数 GITHUB_COPILOT_TOKEN を使用中",
        CopilotTokenSource::SavedPat => "設定欄の Fine-grained PAT を使用中",
        CopilotTokenSource::SoraneCopilotSession => "soraneDocs Copilot サインイン済み",
        CopilotTokenSource::LocalCopilotConfig => "ローカルの GitHub Copilot 認証（Zed / VS Code 等）を自動検出",
        CopilotTokenSource::GitHubAppSession => "GitHub App ログインのトークンを参照中",
    })
}

#[cfg(not(target_family = "wasm"))]
fn copilot_oauth_client_id() -> String {
    std::env::var("GITHUB_COPILOT_CLIENT_ID")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| sorane_github::GITHUB_COPILOT_OAUTH_CLIENT_ID.to_string())
}

#[cfg(any(target_os = "android", target_os = "ios"))]
fn copilot_post_json(url: &str, body: &str) -> Result<(u16, String), String> {
    let client = crate::mobile_google::http_client(std::time::Duration::from_secs(20))?;
    copilot_json_response(
        client.post(url)
            .header("Accept", "application/json")
            .header("Content-Type", "application/json")
            .header("User-Agent", "soraneDocs")
            .body(body.to_owned()),
    )
}

#[cfg(any(target_os = "android", target_os = "ios"))]
fn copilot_get_json(url: &str, headers: &[(&str, String)]) -> Result<(u16, String), String> {
    let client = crate::mobile_google::http_client(std::time::Duration::from_secs(20))?;
    let mut request = client.get(url);
    for (name, value) in headers {
        request = request.header(*name, value.as_str());
    }
    copilot_json_response(request)
}

#[cfg(any(target_os = "android", target_os = "ios"))]
fn copilot_json_response(request: reqwest::blocking::RequestBuilder) -> Result<(u16, String), String> {
    let response = request.send().map_err(|err| format!("GitHub に接続できませんでした: {err}"))?;
    let status = response.status().as_u16();
    let body = response.text().map_err(|err| format!("GitHub の応答を読み取れませんでした: {err}"))?;
    Ok((status, body))
}

#[cfg(not(any(target_family = "wasm", target_os = "android", target_os = "ios")))]
fn copilot_post_json(url: &str, body_json: &str) -> Result<(u16, String), String> {
    use std::io::Write as _;
    use std::process::{Command, Stdio};

    let quote = |value: &str| value.replace('\\', "\\\\").replace('"', "\\\"");
    let curl_config = format!("data = \"{}\"\n", quote(body_json));
    const STATUS_MARKER: &str = "\n__IBIS_HTTP_STATUS__:";
    let mut cmd = Command::new("curl");
    cmd.arg("--disable")
        .arg("-sS")
        .args(["--proto", "=https"])
        .args(["--connect-timeout", "15"])
        .args(["--max-time", "20"])
        .args(["-X", "POST"])
        .args(["-H", "Accept: application/json"])
        .args(["-H", "Content-Type: application/json"])
        .args(["-H", "User-Agent: soraneDocs-Desktop"])
        .args(["--config", "-"])
        .args(["-w", &format!("{STATUS_MARKER}%{{http_code}}")])
        .args(["--globoff", "--url", url])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("failed to launch curl: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(curl_config.as_bytes())
            .map_err(|e| format!("failed to write curl config: {e}"))?;
    }
    let output = child
        .wait_with_output()
        .map_err(|e| format!("curl wait failed: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(if stderr.is_empty() {
            format!("curl exited with {}", output.status)
        } else {
            stderr
        });
    }
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let Some((body, status_str)) = stdout.rsplit_once(STATUS_MARKER) else {
        return Err("HTTP ステータスコードを読み取れませんでした。".into());
    };
    let status = status_str
        .trim()
        .parse::<u16>()
        .map_err(|_| "HTTP ステータスコードが不正です。".to_string())?;
    Ok((status, body.to_string()))
}

#[cfg(not(target_family = "wasm"))]
pub(crate) fn start_copilot_device_flow() -> Result<sorane_github::DeviceCodeResponse, String> {
    let payload = serde_json::json!({
        "client_id": copilot_oauth_client_id(),
        "scope": "read:user",
    })
    .to_string();
    let (status, body) = copilot_post_json(sorane_github::GITHUB_DEVICE_CODE_URL, &payload)?;
    if status >= 400 {
        return Err(format!(
            "デバイスコードの取得に失敗しました (HTTP {status}: {})",
            extract_json_error_message(&body)
        ));
    }
    sorane_github::parse_device_code_response(&body)
}

#[cfg(not(target_family = "wasm"))]
pub(crate) fn poll_copilot_device_token(
    device_code: &str,
) -> Result<sorane_github::DeviceTokenPoll, String> {
    let payload = serde_json::json!({
        "client_id": copilot_oauth_client_id(),
        "device_code": device_code,
        "grant_type": "urn:ietf:params:oauth:grant-type:device_code",
    })
    .to_string();
    let (status, body) = copilot_post_json(sorane_github::GITHUB_OAUTH_TOKEN_URL, &payload)?;
    if status >= 400 {
        return Err(format!(
            "トークン取得に失敗しました (HTTP {status}: {})",
            extract_json_error_message(&body)
        ));
    }
    sorane_github::parse_device_token_response(&body)
}

#[cfg(not(target_family = "wasm"))]
fn load_github_session_token() -> Option<String> {
    let path = crate::app_data::base()?
        .join("ibisOffice")
        .join("sorane-github-session.json");
    let raw = std::fs::read_to_string(path).ok()?;
    let parsed: Value = serde_json::from_str(&raw).ok()?;
    parsed
        .get("access_token")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

#[cfg(not(any(target_family = "wasm", target_os = "android", target_os = "ios")))]
fn copilot_get_json(url: &str, headers: &[(&str, String)]) -> Result<(u16, String), String> {
    use std::io::Write as _;
    use std::process::{Command, Stdio};

    let quote = |value: &str| value.replace('\\', "\\\\").replace('"', "\\\"");
    let mut curl_config = String::new();
    for (name, value) in headers {
        if value.bytes().any(|b| b.is_ascii_control()) {
            return Err("HTTP ヘッダーに無効な文字が含まれています。".into());
        }
        curl_config.push_str(&format!("header = \"{name}: {}\"\n", quote(value)));
    }
    const STATUS_MARKER: &str = "\n__IBIS_HTTP_STATUS__:";
    let mut cmd = Command::new("curl");
    cmd.arg("--disable")
        .arg("-sS")
        .args(["--proto", "=https,http"])
        .args(["--connect-timeout", "15"])
        .args(["--max-time", "20"])
        .args(["--config", "-"])
        .args(["-w", &format!("{STATUS_MARKER}%{{http_code}}")])
        .args(["--globoff", "--url", url])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("failed to launch curl: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(curl_config.as_bytes())
            .map_err(|e| format!("failed to write curl config: {e}"))?;
    }
    let output = child
        .wait_with_output()
        .map_err(|e| format!("curl wait failed: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(if stderr.is_empty() {
            format!("curl exited with {}", output.status)
        } else {
            stderr
        });
    }
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let Some((body, status_str)) = stdout.rsplit_once(STATUS_MARKER) else {
        return Err("HTTP ステータスコードを読み取れませんでした。".into());
    };
    let status = status_str
        .trim()
        .parse::<u16>()
        .map_err(|_| "HTTP ステータスコードが不正です。".to_string())?;
    Ok((status, body.to_string()))
}

#[cfg(not(target_family = "wasm"))]
fn extract_json_error_message(body: &str) -> String {
    if let Ok(v) = serde_json::from_str::<Value>(body) {
        if let Some(msg) = v.pointer("/error/message").and_then(Value::as_str)
            .or_else(|| v.get("message").and_then(Value::as_str))
        {
            return msg.trim().to_string();
        }
    }
    body.trim().chars().take(120).collect()
}

#[cfg(not(target_family = "wasm"))]
fn fetch_copilot_models_with_token(
    api_base: &str,
    bearer_token: &str,
    preferred_model: Option<&str>,
    prefer_fast: bool,
) -> Result<String, (u16, String)> {
    let models_url = format!("{api_base}/models");
    let model_headers = [
        ("Authorization", format!("Bearer {bearer_token}")),
        ("Accept", "application/json".to_string()),
        ("User-Agent", "soraneDocs-Desktop".to_string()),
        ("Editor-Version", sorane_github::COPILOT_EDITOR_VERSION.to_string()),
        ("Editor-Plugin-Version", sorane_github::COPILOT_EDITOR_PLUGIN_VERSION.to_string()),
        ("Copilot-Integration-Id", sorane_github::COPILOT_INTEGRATION_ID.to_string()),
    ];
    let (m_status, m_body) = copilot_get_json(&models_url, &model_headers).map_err(|e| (0, e))?;
    if m_status >= 400 {
        return Err((m_status, extract_json_error_message(&m_body)));
    }
    let models = sorane_github::parse_copilot_models_response(&m_body)
        .map_err(|e| (m_status, format!("モデル一覧解析失敗: {e}")))?;
    let selected = sorane_github::select_copilot_model(&models, preferred_model, prefer_fast)
        .ok_or_else(|| (m_status, "利用可能なチャットモデルがありません".to_string()))?;
    Ok(selected.id.clone())
}

#[cfg(not(target_family = "wasm"))]
fn resolve_copilot_session(
    github_token: &str,
    preferred_model: Option<&str>,
    prefer_fast: bool,
) -> Result<(String, String, String), String> {
    let token_headers = [
        ("Authorization", format!("Bearer {github_token}")),
        ("Accept", "application/json".to_string()),
        ("User-Agent", "soraneDocs-Desktop".to_string()),
        ("X-GitHub-Api-Version", sorane_github::GITHUB_API_VERSION.to_string()),
        ("Editor-Version", sorane_github::COPILOT_EDITOR_VERSION.to_string()),
        ("Editor-Plugin-Version", sorane_github::COPILOT_EDITOR_PLUGIN_VERSION.to_string()),
        ("Copilot-Integration-Id", sorane_github::COPILOT_INTEGRATION_ID.to_string()),
    ];
    let (status, body) = copilot_get_json(sorane_github::GITHUB_COPILOT_TOKEN_URL, &token_headers)?;
    if status == 401 {
        return Err("GitHub の認証トークンが期限切れです。再ログインするか PAT を更新してください。".into());
    }
    if status == 403 || status == 404 {
        let ex_msg = extract_json_error_message(&body);
        // Direct Bearer fallback
        match fetch_copilot_models_with_token(
            sorane_github::GITHUB_COPILOT_API_BASE_URL,
            github_token,
            preferred_model,
            prefer_fast,
        ) {
            Ok(model_id) => {
                return Ok((
                    sorane_github::GITHUB_COPILOT_API_BASE_URL.to_string(),
                    github_token.to_string(),
                    model_id,
                ));
            }
            Err((d_status, d_msg)) => {
                let detail = format!(
                    "token_exchange: HTTP {status} ({ex_msg}); direct: HTTP {d_status} ({d_msg})"
                );
                return Err(explain_ai_error(&format!("copilot_unavailable: {detail}")));
            }
        }
    }
    if status >= 400 {
        let msg = extract_json_error_message(&body);
        return Err(format!("GitHub Copilot トークン取得に失敗しました (HTTP {status}: {msg})。"));
    }
    let copilot = sorane_github::parse_copilot_token_response(&body)
        .map_err(|e| format!("GitHub Copilot トークン応答の解析に失敗しました: {e}"))?;

    match fetch_copilot_models_with_token(&copilot.api_base, &copilot.token, preferred_model, prefer_fast) {
        Ok(model_id) => Ok((copilot.api_base, copilot.token, model_id)),
        Err((401, _)) => Err("GitHub Copilot の認証に失敗しました。再ログインしてください。".into()),
        Err((m_status, m_msg)) => Err(explain_ai_error(&format!(
            "copilot_unavailable: models: HTTP {m_status} ({m_msg})"
        ))),
    }
}

#[cfg(not(target_family = "wasm"))]
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct NativeConnection {
    provider: Provider,
    config: AiConfig,
    display_label: Option<String>,
    upstream_id: Option<String>,
    api_format: crate::ai::connection::ApiFormat,
    reasoning: Option<&'static str>,
}

#[cfg(not(target_family = "wasm"))]
impl NativeConnection {
    fn plain(provider: Provider, config: AiConfig) -> Self {
        Self {
            provider,
            config,
            display_label: None,
            upstream_id: None,
            api_format: crate::ai::connection::ApiFormat::default(),
            reasoning: None,
        }
    }

    pub(crate) fn is_upstream(&self) -> bool {
        self.upstream_id.is_some()
    }

    #[cfg(test)]
    pub(crate) fn upstream_id(&self) -> Option<&str> {
        self.upstream_id.as_deref()
    }

    /// Approximate input budget, with room for the response and estimation error.
    pub(crate) fn input_budget_bytes(&self) -> usize {
        let model_key = format!("ai.context_tokens.{}", self.config.model);
        let tokens = std::env::var("IBIS_AI_CONTEXT_TOKENS").ok()
            .and_then(|value| value.parse::<usize>().ok())
            .or_else(|| crate::settings::get(&model_key)?.parse().ok())
            .unwrap_or(65_536)
            .clamp(4_096, 2_000_000);
        (tokens - tokens / 4) * 3
    }

    pub(crate) fn caption(&self) -> (String, String) {
        #[cfg(not(target_family = "wasm"))]
        if self.config.base_url == crate::mobile_google::CHAT_BASE {
            return ("Google Gemini（Google ログイン）".to_string(), self.config.model.clone());
        }
        let label = self.display_label.clone().unwrap_or_else(|| {
            match self.provider {
                Provider::GitHubCopilot { .. } => ConnectionChoice::GitHubCopilot,
                Provider::OpenAi if self.config.base_url == GEMINI_BASE_URL => ConnectionChoice::Gemini,
                Provider::OpenAi | Provider::OpenAiResponses => ConnectionChoice::OpenAi,
                Provider::Anthropic => ConnectionChoice::Claude,
                Provider::Bedrock => ConnectionChoice::BedrockKey,
                Provider::BedrockProfile { .. } | Provider::BedrockConverse { .. } => {
                    ConnectionChoice::BedrockProfile
                }
            }
            .label()
            .to_string()
        });
        let model = if self.config.model.is_empty() {
            "（接続時に自動選択）".to_string()
        } else {
            self.config.model.clone()
        };
        (label, model)
    }

    pub(crate) fn endpoint(&self) -> Option<&str> {
        let (_, endpoint) = self.config.base_url.split_once("://")?;
        let authority = endpoint.split(['/', '?', '#']).next()?;
        let host = authority.rsplit('@').next()?;
        (!host.is_empty()).then_some(host)
    }

    #[cfg(target_os = "android")]
    pub(crate) fn google_token(&self) -> Option<String> {
        if self.config.base_url != crate::mobile_google::CHAT_BASE {
            return None;
        }
        crate::mobile_google::token(&self.config.api_key)
    }

    fn check_configuration(&self) -> Result<(), String> {
        #[cfg(not(target_family = "wasm"))]
        if self.config.base_url == crate::mobile_google::CHAT_BASE
            && crate::mobile_google::token(&self.config.api_key).is_none()
        {
            return Err("アシスタントの AI 設定から Google にログインしてください。".into());
        }
        if self.endpoint() == Some("api.openai.com") && self.config.api_key.is_empty() {
            #[cfg(any(target_os = "android", target_os = "ios"))]
            return Err("AI 設定から Google にログインするか、API キーを設定してください。".into());
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            return Err("OPENAI_API_KEY を設定するか、設定欄に API キーを入力してください。".into());
        }
        Ok(())
    }

    pub(crate) fn check_connection(&mut self) -> Result<(), String> {
        self.check_connection_with_preference(false)
    }

    pub(crate) fn check_connection_with_preference(&mut self, prefer_fast: bool) -> Result<(), String> {
        self.check_configuration()?;
        match &mut self.provider {
            Provider::GitHubCopilot {
                github_token,
                resolved,
            } => {
                let preferred = (!self.config.model.trim().is_empty())
                    .then_some(self.config.model.trim());
                let (api_base, copilot_token, model_id) =
                    resolve_copilot_session(github_token, preferred, prefer_fast)?;
                self.config.base_url = api_base;
                self.config.api_key = copilot_token;
                self.config.model = model_id;
                *resolved = true;
            }
            Provider::BedrockProfile { profile, region } => {
                let selected_region = bedrock::check_profile(profile.clone(), region.clone())?;
                self.config.base_url = bedrock::messages_url(&selected_region)?;
                *region = Some(selected_region);
            }
            Provider::BedrockConverse {
                base_url,
                region,
                aws_profile,
            } => {
                let resolved_region = crate::ai::aws::resolve_bedrock_region(
                    region,
                    base_url,
                    aws_profile,
                    &crate::ai::aws::SystemSource,
                );
                if region.trim().is_empty() {
                    *region = resolved_region.clone();
                }
                if base_url.trim().is_empty() {
                    let url = crate::ai::connection::bedrock_url(&resolved_region);
                    *base_url = url.clone();
                    self.config.base_url = url;
                }
                let checked = crate::ai::connection::check_base_url(base_url)
                    .map_err(|_| "Bedrock のエンドポイント URL が無効です。".to_string())?;
                if crate::ai::connection::is_bedrock_control_plane_host(&checked.host) {
                    return Err(format!(
                        "Bedrock のエンドポイント URL が管理用エンドポイントです（{}）。空欄にするか {} を使用してください。",
                        checked.url,
                        crate::ai::connection::bedrock_url(&resolved_region),
                    ));
                }
                let has_bearer = aws_profile.trim().is_empty()
                    && crate::ai::aws::AwsSource::var(
                        &crate::ai::aws::SystemSource,
                        "AWS_BEARER_TOKEN_BEDROCK",
                    )
                    .is_some();
                if !has_bearer {
                    let profile = (!aws_profile.trim().is_empty()).then_some(aws_profile.as_str());
                    bedrock::check_profile(profile.map(str::to_string), Some(resolved_region))?;
                }
            }
            _ => {}
        }
        Ok(())
    }
}

#[cfg(not(target_family = "wasm"))]
#[derive(Clone, PartialEq, Eq)]
enum Provider {
    GitHubCopilot { github_token: String, resolved: bool },
    OpenAi,
    OpenAiResponses,
    Anthropic,
    Bedrock,
    BedrockProfile {
        profile: Option<String>,
        region: Option<String>,
    },
    BedrockConverse {
        base_url: String,
        region: String,
        aws_profile: String,
    },
}

#[cfg(not(target_family = "wasm"))]
impl Provider {
    #[cfg(test)]
    fn resolve(
        saved: &AiConfig,
        env: impl Fn(&str) -> Option<String>,
    ) -> Result<(Self, AiConfig), String> {
        Self::resolve_with_bedrock(saved, &BedrockProfileConfig::default(), env)
    }

    fn resolve_with_bedrock(
        saved: &AiConfig,
        bedrock_saved: &BedrockProfileConfig,
        env: impl Fn(&str) -> Option<String>,
    ) -> Result<(Self, AiConfig), String> {
        let env = |name| {
            env(name)
                .map(|value| value.trim().to_string())
                .filter(|s| !s.is_empty())
        };
        let requested = env("IBIS_AI_PROVIDER");
        if requested.as_deref() == Some("gemini") {
            let api_key = env("GEMINI_API_KEY").ok_or("GEMINI_API_KEY を設定してください。")?;
            let model =
                env("GEMINI_MODEL").ok_or("GEMINI_MODEL にモデル ID を設定してください。")?;
            return Ok((
                Self::OpenAi,
                AiConfig {
                    base_url: GEMINI_BASE_URL.into(),
                    model,
                    api_key,
                },
            ));
        }
        let mut provider = match requested.as_deref() {
            Some("openai") => Self::OpenAi,
            Some("anthropic" | "claude") => Self::Anthropic,
            Some("bedrock") => Self::Bedrock,
            Some(_) => return Err("IBIS_AI_PROVIDER: openai / anthropic / bedrock / gemini".into()),
            None if env("CLAUDE_CODE_USE_BEDROCK").as_deref() == Some("1") => Self::Bedrock,
            None if !saved.api_key.is_empty()
                || !saved.base_url.is_empty()
                || !saved.model.is_empty()
                || env("IBIS_AI_API_KEY").is_some()
                || env("OPENAI_API_KEY").is_some()
                || env("OPENAI_BASE_URL").is_some() =>
            {
                Self::OpenAi
            }
            None => match (env("ANTHROPIC_API_KEY"), env("AWS_BEARER_TOKEN_BEDROCK")) {
                (Some(_), Some(_)) => {
                    return Err(
                        "IBIS_AI_PROVIDER で anthropic または bedrock を選んでください。".into(),
                    );
                }
                (Some(_), None) => Self::Anthropic,
                (None, Some(_)) => Self::Bedrock,
                (None, None) if env("IBIS_BEDROCK_MODEL_ID").is_some() => Self::Bedrock,
                (None, None) => Self::OpenAi,
            },
        };

        let (base_url, model, api_key) = match provider {
            Self::OpenAi => {
                let saved_value = |value: &String| (!value.is_empty()).then(|| value.clone());
                let custom_base = env("IBIS_AI_BASE_URL").or_else(|| saved_value(&saved.base_url));
                let standard_base = env("OPENAI_BASE_URL").filter(|_| custom_base.is_none());
                let api_key = if standard_base.is_some() {
                    env("OPENAI_API_KEY")
                } else {
                    saved_value(&saved.api_key)
                        .or_else(|| env("IBIS_AI_API_KEY"))
                        .or_else(|| env("OPENAI_API_KEY"))
                };
                (
                    custom_base.or(standard_base).unwrap_or_else(|| DEFAULT_BASE_URL.into()),
                    env("IBIS_AI_MODEL")
                        .or_else(|| saved_value(&saved.model))
                        .unwrap_or_else(|| DEFAULT_MODEL.into()),
                    api_key.unwrap_or_default(),
                )
            }
            Self::Anthropic | Self::Bedrock => {
                let key_name = if provider == Self::Anthropic {
                    "ANTHROPIC_API_KEY"
                } else {
                    "AWS_BEARER_TOKEN_BEDROCK"
                };
                let api_key = env(key_name);
                let model = env("ANTHROPIC_MODEL")
                    .or_else(|| env("IBIS_AI_MODEL"))
                    .or_else(|| match provider {
                        Self::Bedrock => env("IBIS_BEDROCK_MODEL_ID"),
                        _ => None,
                    })
                    .or_else(|| env("ANTHROPIC_DEFAULT_MODEL"))
                    .or_else(|| match provider {
                        Self::Bedrock => {
                            let saved_model = bedrock_saved.model.trim();
                            (!saved_model.is_empty()).then(|| saved_model.to_string())
                        }
                        _ => None,
                    })
                    .ok_or_else(|| {
                        "ANTHROPIC_MODEL にモデル ID を設定してください。".to_string()
                    })?;
                let base_url = if provider == Self::Anthropic {
                    if api_key.is_none() {
                        return Err(format!("{key_name} を設定してください。"));
                    }
                    "https://api.anthropic.com/v1".into()
                } else {
                    let region = (!bedrock_saved.region.trim().is_empty())
                        .then(|| bedrock_saved.region.trim().to_string())
                        .or_else(|| env("AWS_REGION"))
                        .or_else(|| env("AWS_DEFAULT_REGION"));
                    let profile = (!bedrock_saved.profile.trim().is_empty())
                        .then(|| bedrock_saved.profile.trim().to_string());
                    if api_key.is_none() {
                        if let Some(region) = &region {
                            bedrock::messages_url(region)?;
                        }
                        provider = Self::BedrockProfile { profile, region };
                        String::new()
                    } else {
                        let region = region.ok_or_else(|| {
                            "AWS_REGION または AWS_DEFAULT_REGION を設定してください。".to_string()
                        })?;
                        bedrock::messages_url(&region)?
                            .trim_end_matches("/messages")
                            .to_string()
                    }
                };
                let api_key = api_key.unwrap_or_default();
                (base_url, model, api_key)
            }
            Self::BedrockProfile { .. }
            | Self::BedrockConverse { .. }
            | Self::OpenAiResponses
            | Self::GitHubCopilot { .. } => unreachable!(),
        };
        Ok((
            provider,
            AiConfig {
                base_url,
                model,
                api_key,
            },
        ))
    }
}

#[cfg(not(target_family = "wasm"))]
fn messages_request(
    model: &str,
    messages: &[ChatMessage],
    tools: Vec<ToolDefinition>,
) -> Result<Vec<u8>, String> {
    use serde_json::json;

    let mut system = Vec::new();
    let mut turns: Vec<(&str, Vec<Value>)> = Vec::new();
    for message in messages {
        if message.role == "system" {
            system.extend(message.content.as_deref());
            continue;
        }
        let mut blocks = Vec::new();
        let role = if message.role == "tool" {
            blocks.push(json!({
                "type": "tool_result",
                "tool_use_id": message.tool_call_id,
                "content": message.content.as_deref().unwrap_or(""),
            }));
            "user"
        } else {
            if let Some(text) = message.content.as_deref().filter(|text| !text.is_empty()) {
                blocks.push(json!({"type": "text", "text": text}));
            }
            for call in message.tool_calls.iter().flatten() {
                let input: Value = serde_json::from_str(&call.function.arguments)
                    .map_err(|_| "ツールの引数を JSON として読み込めませんでした。".to_string())?;
                blocks.push(json!({
                    "type": "tool_use", "id": call.id, "name": call.function.name, "input": input,
                }));
            }
            message.role.as_str()
        };
        if !blocks.is_empty() {
            if let Some((_, previous)) =
                turns.last_mut().filter(|(last_role, _)| *last_role == role)
            {
                previous.extend(blocks);
            } else {
                turns.push((role, blocks));
            }
        }
    }
    let mut request = json!({
        "model": model,
        "max_tokens": 8192,
        "stream": true,
        "messages": turns.into_iter().map(|(role, content)| json!({"role": role, "content": content})).collect::<Vec<_>>(),
    });
    if !system.is_empty() {
        request["system"] = json!(system.join("\n\n"));
    }
    if !tools.is_empty() {
        request["tools"] = json!(
            tools
                .into_iter()
                .map(|tool| json!({
                    "name": tool.function.name,
                    "description": tool.function.description,
                    "input_schema": crate::ai::chat::claude_tool_schema(tool.function.parameters),
                }))
                .collect::<Vec<_>>()
        );
    }
    serde_json::to_vec(&request).map_err(|e| format!("failed to serialize request: {e}"))
}

#[cfg(not(target_family = "wasm"))]
impl SseStreamParser {
    fn feed_messages_line(&mut self, line: &str) -> Result<Option<SseEvent>, String> {
        let Some(data) = line.trim().strip_prefix("data:") else {
            return Ok(None);
        };
        let event: Value =
            serde_json::from_str(data).map_err(|e| format!("failed to parse SSE chunk: {e}"))?;
        let kind = event["type"].as_str().unwrap_or_default();
        let index = event["index"].as_u64().unwrap_or_default() as usize;
        let block = &event["content_block"];
        let delta = &event["delta"];
        let text = match kind {
            "content_block_start" if block["type"] == "tool_use" => {
                self.tool_calls.insert(
                    index,
                    PartialToolCall {
                        id: block["id"].as_str().unwrap_or_default().into(),
                        name: block["name"].as_str().unwrap_or_default().into(),
                        arguments: String::new(),
                        gemini_signature: None,
                    },
                );
                None
            }
            "content_block_start" if block["type"] == "text" => block["text"].as_str(),
            "content_block_delta" if delta["type"] == "text_delta" => delta["text"].as_str(),
            "content_block_delta" if delta["type"] == "input_json_delta" => {
                if let Some(call) = self.tool_calls.get_mut(&index) {
                    call.arguments
                        .push_str(delta["partial_json"].as_str().unwrap_or_default());
                }
                None
            }
            "message_delta" => {
                self.finish_reason = delta["stop_reason"].as_str().map(|reason| {
                    match reason {
                        "end_turn" | "stop_sequence" => "stop",
                        "tool_use" => "tool_calls",
                        "max_tokens" | "model_context_window_exceeded" => "length",
                        "refusal" => "content_filter",
                        other => other,
                    }
                    .to_string()
                });
                None
            }
            "message_stop" => {
                self.received_done = true;
                return Ok(Some(SseEvent::Done));
            }
            "error" => return Err("Messages API のストリームでエラーが発生しました。".into()),
            _ => None,
        };
        Ok(text.filter(|text| !text.is_empty()).map(|text| {
            self.content.push_str(text);
            SseEvent::TextDelta(text.into())
        }))
    }
}

#[cfg(not(target_family = "wasm"))]
fn process_env(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

#[cfg(not(target_family = "wasm"))]
fn openai_responses_url(config: &AiConfig) -> Option<String> {
    let base = config.base_url.trim_end_matches('/');
    if base.ends_with("/responses") {
        return Some(base.to_string());
    }
    let base = base.strip_suffix("/chat/completions").unwrap_or(base);
    let model = config.model.to_ascii_lowercase();
    let gpt_62 = model == "gpt-6.2" || model.starts_with("gpt-6.2-");
    (base == DEFAULT_BASE_URL && gpt_62).then(|| format!("{base}/responses"))
}

#[cfg(not(target_family = "wasm"))]
fn responses_required(error: &str) -> bool {
    let error = error.to_ascii_lowercase();
    error.starts_with("http 400:")
        && error.contains("reasoning_effort")
        && error.contains("function tools")
        && error.contains("/responses")
}

#[cfg(not(target_family = "wasm"))]
fn responses_request(model: &str, messages: &[ChatMessage], tools: Vec<ToolDefinition>) -> Value {
    use serde_json::json;
    let mut input = Vec::new();
    for message in messages {
        if !message.responses_output.is_empty() {
            input.extend(message.responses_output.iter().cloned());
            continue;
        }
        if message.role == "tool" {
            input.push(json!({
                "type": "function_call_output", "call_id": message.tool_call_id,
                "output": message.content.as_deref().unwrap_or(""),
            }));
            continue;
        }
        if let Some(content) = &message.content {
            let role = if message.role == "system" {
                "developer"
            } else {
                &message.role
            };
            input.push(json!({"role": role, "content": content}));
        }
        for call in message.tool_calls.iter().flatten() {
            input.push(json!({
                "type": "function_call", "call_id": call.id,
                "name": call.function.name, "arguments": call.function.arguments,
            }));
        }
    }
    let tools: Vec<_> = tools.into_iter().map(|tool| json!({
        "type": "function", "name": tool.function.name, "description": tool.function.description,
        "parameters": tool.function.parameters, "strict": false,
    })).collect();
    json!({"model": model, "input": input, "tools": tools, "store": false, "stream": true})
}

#[cfg(not(target_family = "wasm"))]
fn accept_responses_line(
    outcome: &mut CompletionOutcome,
    line: &str,
    on_delta: &mut impl FnMut(&str),
) -> Result<(), String> {
    let Some(data) = line.trim().strip_prefix("data:") else {
        return Ok(());
    };
    let data = data.trim();
    if data == "[DONE]" {
        return Ok(());
    }
    let event: Value = serde_json::from_str(data)
        .map_err(|error| format!("Responses API のストリームを読み取れませんでした: {error}"))?;
    match event["type"].as_str() {
        Some("response.output_text.delta" | "response.refusal.delta") => {
            if let Some(delta) = event["delta"].as_str() {
                outcome.content.push_str(delta);
                on_delta(delta);
            }
        }
        Some("response.completed") => {
            let items = event["response"]["output"]
                .as_array()
                .ok_or_else(|| "Responses API の完了イベントに出力がありません。".to_string())?;
            for item in items {
                if item["type"] == "function_call" {
                    let (Some(id), Some(name), Some(arguments)) = (
                        item["call_id"].as_str(),
                        item["name"].as_str(),
                        item["arguments"].as_str(),
                    ) else {
                        return Err("Responses API から不完全なツール呼び出しが返りました。".into());
                    };
                    outcome.tool_calls.push(ToolCall {
                        id: id.into(),
                        kind: "function".into(),
                        function: ToolCallFunction {
                            name: name.into(),
                            arguments: arguments.into(),
                        },
                    });
                }
            }
            outcome.responses_output = items.clone();
            outcome.finish_reason = Some(
                if outcome.tool_calls.is_empty() {
                    "stop"
                } else {
                    "tool_calls"
                }
                .into(),
            );
            outcome.received_done = true;
        }
        Some("response.incomplete") => {
            return Err("Responses API の応答が途中で終了しました。".into());
        }
        Some("error" | "response.failed") => {
            return Err(event
                .pointer("/response/error/message")
                .or_else(|| event.get("message"))
                .and_then(Value::as_str)
                .unwrap_or("Responses API の処理に失敗しました。")
                .into());
        }
        _ => {}
    }
    Ok(())
}

/// Send a streaming assistant request and invoke `on_delta` for each text chunk.
///
/// Retry once on a Chat Completions reasoning-effort mismatch, using Responses
/// when the server explicitly suggests it.
#[cfg(not(target_family = "wasm"))]
pub(crate) async fn stream_chat_completion(
    connection: &NativeConnection,
    messages: &[ChatMessage],
    tools: Vec<ToolDefinition>,
    mut on_delta: impl FnMut(&str),
) -> Result<CompletionOutcome, String> {
    let mut conn = connection.clone();
    #[cfg(target_os = "android")]
    if let Provider::GitHubCopilot { github_token, .. } = &conn.provider
        && load_sorane_copilot_session_token().as_ref() != Some(github_token)
    {
        return Err("モデル選択から GitHub に再ログインしてください。".into());
    }
    #[cfg(any(target_os = "android", target_os = "ios"))]
    conn.check_configuration()?;
    if let Provider::GitHubCopilot { resolved: false, .. } = conn.provider {
        conn.check_connection()?;
    }
    let NativeConnection {
        provider,
        mut config,
        upstream_id,
        api_format,
        reasoning,
        ..
    } = conn;
    if let Provider::BedrockConverse {
        base_url,
        region,
        aws_profile,
    } = provider
    {
        let resolved_region = crate::ai::aws::resolve_bedrock_region(
            &region,
            &base_url,
            &aws_profile,
            &crate::ai::aws::SystemSource,
        );
        let model = if config.model.trim().is_empty() {
            crate::ai::connection::bedrock_builtin_models_for_region(&resolved_region)
                .into_iter()
                .next()
                .unwrap_or_default()
        } else {
            config.model
        };
        let body = bedrock_converse_body(messages, &tools).to_string();
        return stream_bedrock_converse(
            base_url,
            region,
            aws_profile,
            model,
            upstream_id,
            body,
            &mut on_delta,
        )
        .await;
    }
    if matches!(provider, Provider::GitHubCopilot { .. }) {
        return stream_chat_completion_once(
            &config,
            provider,
            messages,
            tools,
            None,
            &mut on_delta,
        )
        .await;
    }
    if provider == Provider::OpenAi
        && api_format != crate::ai::connection::ApiFormat::Chat
        && let Some(url) = openai_responses_url(&config)
    {
        config.base_url = url;
        return match stream_chat_completion_once(
            &config,
            Provider::OpenAiResponses,
            messages,
            tools.clone(),
            reasoning,
            &mut on_delta,
        )
        .await
        {
            Err(err)
                if reasoning.is_some()
                    && err.starts_with("HTTP 400:")
                    && err.to_ascii_lowercase().contains("reasoning") =>
            {
                stream_chat_completion_once(
                    &config,
                    Provider::OpenAiResponses,
                    messages,
                    tools,
                    None,
                    &mut on_delta,
                )
                .await
            }
            other => other,
        };
    }
    if provider == Provider::OpenAiResponses {
        return match stream_chat_completion_once(
            &config,
            Provider::OpenAiResponses,
            messages,
            tools.clone(),
            reasoning,
            &mut on_delta,
        )
        .await
        {
            Err(err)
                if reasoning.is_some()
                    && err.starts_with("HTTP 400:")
                    && err.to_ascii_lowercase().contains("reasoning") =>
            {
                stream_chat_completion_once(
                    &config,
                    Provider::OpenAiResponses,
                    messages,
                    tools,
                    None,
                    &mut on_delta,
                )
                .await
            }
            other => other,
        };
    }
    if provider != Provider::OpenAi {
        let outcome =
            stream_chat_completion_once(&config, provider, messages, tools, None, &mut on_delta)
                .await?;
        if !outcome.received_done {
            return Err("Messages API の応答が途中で終了しました。".into());
        }
        return Ok(outcome);
    }
    let config = &config;
    let initial = reasoning.or_else(|| default_reasoning_effort(&config.model, !tools.is_empty()));
    match stream_chat_completion_once(
        config,
        Provider::OpenAi,
        messages,
        tools.clone(),
        initial,
        &mut on_delta,
    )
    .await
    {
        Ok(outcome) => Ok(outcome),
        Err(err)
            if api_format != crate::ai::connection::ApiFormat::Chat
                && responses_required(&err) =>
        {
            if let Some(id) = &upstream_id {
                crate::ai::connection::remember_responses(id);
            }
            let mut config = config.clone();
            config.base_url = build_responses_url(&config.base_url);
            match stream_chat_completion_once(
                &config,
                Provider::OpenAiResponses,
                messages,
                tools.clone(),
                reasoning,
                &mut on_delta,
            )
            .await
            {
                Err(err)
                    if reasoning.is_some()
                        && err.starts_with("HTTP 400:")
                        && err.to_ascii_lowercase().contains("reasoning") =>
                {
                    stream_chat_completion_once(
                        &config,
                        Provider::OpenAiResponses,
                        messages,
                        tools,
                        None,
                        &mut on_delta,
                    )
                    .await
                }
                other => other,
            }
        }
        Err(err)
            if err.starts_with("HTTP 400:")
                && err.to_ascii_lowercase().contains("reasoning_effort") =>
        {
            let fallback = if initial.is_some() {
                None
            } else {
                Some("none")
            };
            stream_chat_completion_once(
                config,
                Provider::OpenAi,
                messages,
                tools,
                fallback,
                &mut on_delta,
            )
            .await
        }
        Err(err) => Err(err),
    }
}

#[cfg(not(target_family = "wasm"))]
async fn stream_chat_completion_once(
    config: &AiConfig,
    provider: Provider,
    messages: &[ChatMessage],
    tools: Vec<ToolDefinition>,
    reasoning_effort: Option<&'static str>,
    on_delta: &mut impl FnMut(&str),
) -> Result<CompletionOutcome, String> {
    use futures::StreamExt as _;
    use std::io::{BufRead as _, BufReader as StdBufReader};
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    use std::{io::Write as _, process::{Command, Stdio}};

    let responses = provider == Provider::OpenAiResponses;
    let is_copilot = matches!(provider, Provider::GitHubCopilot { .. });
    let (url, payload) = if responses {
        let mut body = responses_request(&config.model, messages, tools);
        if let Some(effort) = reasoning_effort
            && let Some(obj) = body.as_object_mut()
        {
            obj.insert("reasoning".into(), serde_json::json!({ "effort": effort }));
        }
        (
            config.base_url.clone(),
            serde_json::to_vec(&body)
                .map_err(|error| format!("failed to serialize request: {error}"))?,
        )
    } else if provider == Provider::OpenAi || is_copilot {
        let url = config.completions_url();
        let request = ChatCompletionRequest {
            model: &config.model,
            messages,
            tools,
            reasoning_effort,
            stream: true,
        };
        #[cfg(any(target_os = "android", target_os = "ios"))]
        let oauth = url == crate::mobile_google::CHAT_COMPLETIONS_URL;
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        let oauth = false;
        let compatible = url.strip_prefix(GEMINI_BASE_URL) == Some("/chat/completions");
        let payload = if oauth || compatible {
            let mut json = serde_json::json!(request);
            #[cfg(any(target_os = "android", target_os = "ios"))]
            if oauth {
                json["messages"] = serde_json::json!(gemini_chat_messages(messages));
            }
            if compatible {
                json["messages"] = serde_json::json!(gemini_compatible_messages(messages));
            }
            serde_json::to_vec(&json)
        } else {
            serde_json::to_vec(&request)
        }.map_err(|e| format!("failed to serialize request: {e}"))?;
        (url, payload)
    } else {
        (
            format!("{}/messages", config.base_url),
            messages_request(&config.model, messages, tools)?,
        )
    };
    // Send curl configuration over stdin so credentials stay out of process arguments.
    let api_key = config.api_key.clone();
    let (tx, mut rx) = futures::channel::mpsc::unbounded::<Result<Option<String>, String>>();

    let model = config.model.clone();
    let openai = responses || provider == Provider::OpenAi || is_copilot;
    #[cfg(any(target_os = "android", target_os = "ios"))]
    std::thread::spawn(move || {
        if let Provider::BedrockProfile { profile, region } = provider {
            let result = bedrock::stream_profile(profile, region, &model, &payload, |event| {
                tx.unbounded_send(Ok(Some(event))).is_ok()
            });
            let _ = tx.unbounded_send(result.map(|()| None));
            return;
        }
        let result = (|| -> Result<(), String> {
            use reqwest::header::{ACCEPT, CONTENT_TYPE};
            use std::time::Duration;

            let client = crate::mobile_google::http_client(Duration::from_secs(180))?;
            let is_google_oauth = url == crate::mobile_google::CHAT_COMPLETIONS_URL;
            let token = if is_google_oauth {
                crate::mobile_google::token(&api_key)
                    .ok_or_else(|| "アシスタントの AI 設定から Google にログインしてください。".to_string())?
            } else {
                api_key
            };
            let mut request = client.post(&url)
                .header(CONTENT_TYPE, "application/json")
                .header(ACCEPT, "text/event-stream")
                .body(payload);
            if !token.is_empty() {
                request = if openai {
                    request.bearer_auth(&token)
                } else {
                    request.header("x-api-key", &token)
                };
            }
            if is_copilot {
                request = request
                    .header("User-Agent", "soraneDocs")
                    .header("Editor-Version", sorane_github::COPILOT_EDITOR_VERSION)
                    .header("Editor-Plugin-Version", sorane_github::COPILOT_EDITOR_PLUGIN_VERSION)
                    .header("Copilot-Integration-Id", sorane_github::COPILOT_INTEGRATION_ID)
                    .header("Openai-Intent", "conversation-panel");
            } else if !openai {
                request = request.header("anthropic-version", "2023-06-01");
            }
            let response = request.send().map_err(|err| format!("AI API に接続できませんでした: {err}"))?;
            if is_google_oauth {
                crate::mobile_google::update_session(&token, &response);
            }
            if !response.status().is_success() {
                return Err(crate::mobile_google::response_error(response));
            }
            for line in StdBufReader::new(response).lines() {
                let line = line.map_err(|err| format!("AI の応答を受信できませんでした: {err}"))?;
                if tx.unbounded_send(Ok(Some(line))).is_err() {
                    break;
                }
            }
            Ok(())
        })();
        let _ = tx.unbounded_send(result.map(|()| None));
    });
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    std::thread::spawn(move || {
        if let Provider::BedrockProfile { profile, region } = provider {
            let result = bedrock::stream_profile(profile, region, &model, &payload, |event| {
                tx.unbounded_send(Ok(Some(event))).is_ok()
            });
            let _ = tx.unbounded_send(result.map(|()| None));
            return;
        }
        if url == crate::mobile_google::CHAT_COMPLETIONS_URL {
            let result = (|| -> Result<(), String> {
                use reqwest::header::{ACCEPT, CONTENT_TYPE};
                use std::time::Duration;
                let client = crate::mobile_google::http_client(Duration::from_secs(180))?;
                let token = crate::mobile_google::token(&api_key)
                    .ok_or_else(|| "アシスタントの AI 設定から Google にログインしてください。".to_string())?;
                let response = client
                    .post(&url)
                    .header(CONTENT_TYPE, "application/json")
                    .header(ACCEPT, "text/event-stream")
                    .bearer_auth(&token)
                    .body(payload)
                    .send()
                    .map_err(|err| format!("AI API に接続できませんでした: {err}"))?;
                crate::mobile_google::update_session(&token, &response);
                if !response.status().is_success() {
                    return Err(crate::mobile_google::response_error(response));
                }
                for line in StdBufReader::new(response).lines() {
                    let line = line.map_err(|err| format!("AI の応答を受信できませんでした: {err}"))?;
                    if tx.unbounded_send(Ok(Some(line))).is_err() {
                        break;
                    }
                }
                Ok(())
            })();
            let _ = tx.unbounded_send(result.map(|()| None));
            return;
        }
        let quote = |value: &str| value.replace('\\', "\\\\").replace('"', "\\\"");
        let payload = std::str::from_utf8(&payload).expect("JSON is UTF-8");
        let mut curl_config = format!("data = \"{}\"\n", quote(payload));
        if !api_key.is_empty() {
            if api_key.bytes().any(|byte| byte.is_ascii_control()) {
                let _ = tx.unbounded_send(Err("API キーに無効な文字が含まれています。".into()));
                return;
            }
            let header = if openai {
                "Authorization: Bearer "
            } else {
                "x-api-key: "
            };
            curl_config.push_str(&format!("header = \"{header}{}\"\n", quote(&api_key)));
        }
        const STATUS_MARKER: &str = "__IBIS_HTTP_STATUS__:";
        let mut cmd = Command::new("curl");
        cmd.arg("--disable")
            .arg("-sS")
            .arg("-N")
            .args(["--proto", "=https,http"])
            .args(["--connect-timeout", "15"])
            .args(["--max-time", "180"])
            .args(["-X", "POST"])
            .args(["-H", "Content-Type: application/json"])
            .args(["-H", "Accept: text/event-stream"]);
        if is_copilot {
            cmd.args(["-H", "User-Agent: soraneDocs-Desktop"])
                .args(["-H", &format!("Editor-Version: {}", sorane_github::COPILOT_EDITOR_VERSION)])
                .args([
                    "-H",
                    &format!("Editor-Plugin-Version: {}", sorane_github::COPILOT_EDITOR_PLUGIN_VERSION),
                ])
                .args(["-H", &format!("Copilot-Integration-Id: {}", sorane_github::COPILOT_INTEGRATION_ID)])
                .args(["-H", "Openai-Intent: conversation-panel"]);
        } else if !openai {
            cmd.args(["-H", "anthropic-version: 2023-06-01"]);
        }
        cmd.args(["--config", "-"])
            .args(["-w", &format!("\n{STATUS_MARKER}%{{http_code}}\n")])
            .args(["--globoff", "--url", &url])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                let _ = tx.unbounded_send(Err(format!("failed to launch curl: {e}")));
                return;
            }
        };

        if let Some(mut stdin) = child.stdin.take() {
            if let Err(e) = stdin.write_all(curl_config.as_bytes()) {
                let _ = tx.unbounded_send(Err(format!("failed to write request body: {e}")));
                let _ = child.kill();
                let _ = child.wait();
                return;
            }
        }

        let Some(stdout) = child.stdout.take() else {
            let _ = tx.unbounded_send(Err("missing curl stdout".to_string()));
            let _ = child.wait();
            return;
        };

        let mut reader = StdBufReader::new(stdout);
        let mut line = String::new();
        let mut http_status: Option<u16> = None;
        let mut raw_body = String::new();
        loop {
            line.clear();
            match reader.read_line(&mut line) {
                Ok(0) => break,
                Ok(_) => {
                    if let Some(code_str) = line.trim().strip_prefix(STATUS_MARKER) {
                        http_status = code_str.trim().parse::<u16>().ok();
                        continue;
                    }
                    if raw_body.len() < 4096 {
                        raw_body.push_str(&line);
                    }
                    if tx.unbounded_send(Ok(Some(line.clone()))).is_err() {
                        let _ = child.kill();
                        break;
                    }
                }
                Err(e) => {
                    let _ = tx.unbounded_send(Err(format!("stream read error: {e}")));
                    break;
                }
            }
        }

        let output = child.wait_with_output();
        if let Ok(out) = output {
            if !out.status.success() {
                let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
                let msg = if stderr.is_empty() {
                    format!("curl exited with {}", out.status)
                } else {
                    stderr
                };
                let _ = tx.unbounded_send(Err(msg));
                return;
            }
        }
        if let Some(code) = http_status {
            if code >= 400 {
                let _ = tx.unbounded_send(Err(if openai {
                    format!("HTTP {code}: {}", raw_body.trim())
                } else {
                    format!("Messages API のリクエストに失敗しました (HTTP {code})。")
                }));
                return;
            }
        }
        let _ = tx.unbounded_send(Ok(None));
    });

    if responses {
        let mut outcome = CompletionOutcome::default();
        while let Some(Some(line)) = rx.next().await.transpose()? {
            accept_responses_line(&mut outcome, &line, on_delta)?;
            if outcome.received_done {
                return Ok(outcome);
            }
        }
        return Err("Responses API の応答が途中で終了しました。".into());
    }

    let mut parser = SseStreamParser::default();
    while let Some(item) = rx.next().await {
        match item? {
            None => break,
            Some(line) => match if openai {
                parser.feed_line(&line)?
            } else {
                parser.feed_messages_line(&line)?
            } {
                Some(SseEvent::TextDelta(delta)) => on_delta(&delta),
                Some(SseEvent::Done) => break,
                None => {}
            },
        }
    }
    Ok(parser.into_outcome())
}

#[derive(Clone, Debug, Deserialize)]
pub struct BrowserModel {
    pub key: String,
    pub label: String,
    #[serde(rename = "maxInputChars", default = "default_browser_max_input_chars")]
    pub max_input_chars: usize,
    #[serde(default)]
    pub fast: bool,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(rename = "inputPrice", default)]
    pub input_price: Option<String>,
    #[serde(rename = "outputPrice", default)]
    pub output_price: Option<String>,
}

fn default_browser_max_input_chars() -> usize {
    24_000
}

#[derive(Clone, Debug, Deserialize)]
pub struct BrowserCatalog {
    #[serde(default)]
    pub csrf: String,
    #[serde(default)]
    pub provider: Option<String>,
    #[serde(default)]
    pub models: Vec<BrowserModel>,
    #[serde(rename = "defaultModel", alias = "default_model", default)]
    pub default_model: Option<String>,
    #[serde(rename = "completionModel", alias = "completion_model", default)]
    pub completion_model: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub detail: Option<String>,
}

thread_local! {
    static BROWSER_CSRF: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
    static BROWSER_CACHED_CATALOG: std::cell::RefCell<Option<(BrowserProvider, BrowserCatalog)>> = const { std::cell::RefCell::new(None) };
}

pub fn set_browser_csrf(token: &str) {
    BROWSER_CSRF.with(|slot| *slot.borrow_mut() = token.to_string());
}

pub fn browser_csrf() -> String {
    BROWSER_CSRF.with(|slot| slot.borrow().clone())
}

#[cfg(target_family = "wasm")]
pub fn cache_browser_catalog(provider: BrowserProvider, catalog: &BrowserCatalog) {
    BROWSER_CACHED_CATALOG.with(|slot| *slot.borrow_mut() = Some((provider, catalog.clone())));
}

#[cfg(target_family = "wasm")]
pub fn cached_browser_catalog(provider: BrowserProvider) -> Option<BrowserCatalog> {
    BROWSER_CACHED_CATALOG.with(|slot| {
        slot.borrow()
            .as_ref()
            .filter(|(p, _)| *p == provider)
            .map(|(_, c)| c.clone())
    })
}

/// Turn a Worker or direct-API error code (optionally `"code: detail"`) into a sentence for the Assistant pane or inline completion bar.
pub fn explain_ai_error(raw: &str) -> String {
    let (code, detail) = match raw.split_once(": ") {
        Some((c, d)) if matches!(
            c,
            "login_required"
                | "google_login_required"
                | "gemini_scope_required"
                | "google_oauth_not_configured"
                | "invalid_csrf"
                | "invalid_origin"
                | "invalid_model"
                | "invalid_message"
                | "too_long"
                | "rate_limited"
                | "quota_exceeded"
                | "copilot_unavailable"
                | "ai_not_configured"
                | "invalid_api_key"
                | "network_error"
                | "ai_failed"
        ) =>
        {
            (c, Some(d.trim()))
        }
        _ => (raw, None),
    };
    let base = match code {
        "login_required" => "ログインが必要です。スタート画面の「クラウド連携」からログインするか、設定で Copilot PAT (github_pat_...) を入力してください。".to_string(),
        "google_login_required" => "Google アカウントでのログインが必要です。アシスタントの「設定」またはスタート画面の「クラウド連携」から Google でログインしてください。".to_string(),
        "gemini_scope_required" => "Gemini API の利用権限が許可されていません。アシスタントの「設定」の「Google でログイン（Gemini 連携）」から再認証してください。".to_string(),
        "google_oauth_not_configured" => "このデプロイ先では Google OAuth が設定されていません。".to_string(),
        "invalid_csrf" => "ログイン情報を確認できませんでした。アシスタントを開き直してください。".to_string(),
        "invalid_origin" => "このページからはアシスタントを使えません。docs.sorane.dev で開いてください。".to_string(),
        "invalid_model" => "選んだモデルは使えません。モデル一覧を再取得して選択し直してください。".to_string(),
        "invalid_message" => "この依頼は送れませんでした。".to_string(),
        "too_long" => "文書が選んだモデルの上限を超えています。".to_string(),
        "rate_limited" => "短時間に送りすぎました。少し待ってからもう一度試してください。".to_string(),
        "quota_exceeded" => "今日の利用回数の上限に達しました。".to_string(),
        "copilot_unavailable" | "ai_not_configured" => "GitHub Copilot API にアクセスできません。GitHub App トークンが拒否された場合は、アシスタントの「設定」で Copilot Requests (Read-only) 権限付きの Fine-grained PAT (github_pat_...) を設定するか、別 API（OpenAI・Gemini・Claude 等）に切り替えてください。".to_string(),
        "invalid_api_key" => "API キーが無効です。アシスタントの「設定」で API キーを確認してください。".to_string(),
        "network_error" | "Failed to fetch" => "API サーバーに接続できませんでした（ネットワーク・CORS・エンドポイント設定を確認してください）。".to_string(),
        "ai_failed" => "応答を受け取れませんでした。".to_string(),
        "aborted" => String::new(),
        other => other.to_string(),
    };
    match detail.filter(|d| !d.is_empty()) {
        Some(d) if !base.is_empty() => format!("{base} [詳細: {d}]"),
        _ => base,
    }
}

/// UTF-16 code units, matching the Worker's `String.length` cap.
pub(crate) fn utf16_units(text: &str) -> usize {
    text.encode_utf16().count()
}

/// Keep a browser request inside the server's message count and character cap.
/// System and tool messages are dropped. The newest user message stays.
#[cfg_attr(not(any(target_family = "wasm", test)), allow(dead_code))]
pub(crate) fn fit_browser_messages(prior: &[ChatMessage], latest: String, budget: usize) -> Result<Vec<ChatMessage>, ()> {
    const MAX_OUTBOUND: usize = 12;
    if latest.trim().is_empty() || utf16_units(&latest) > budget {
        return Err(());
    }
    let mut messages: Vec<ChatMessage> = prior
        .iter()
        .filter(|message| {
            matches!(message.role.as_str(), "user" | "assistant")
                && message.tool_calls.is_none()
                && message.tool_call_id.is_none()
                && message.content.as_ref().is_some_and(|content| !content.trim().is_empty())
        })
        .cloned()
        .collect();
    messages.push(ChatMessage::user(latest));
    while messages.len() > MAX_OUTBOUND {
        messages.remove(0);
    }
    while messages.len() > 1 && browser_message_units(&messages) > budget {
        messages.remove(0);
    }
    if browser_message_units(&messages) > budget { Err(()) } else { Ok(messages) }
}

#[cfg_attr(not(any(target_family = "wasm", test)), allow(dead_code))]
fn browser_message_units(messages: &[ChatMessage]) -> usize {
    messages.iter().map(|message| utf16_units(message.content.as_deref().unwrap_or(""))).sum()
}

/// Filter outbound browser messages while ALWAYS preserving `system` instructions.
/// When `use_tools` is false (e.g. inline completion or selection rewrite), only tool-call
/// and tool-result messages are omitted.
#[cfg_attr(not(any(target_family = "wasm", test)), allow(dead_code))]
pub(crate) fn filter_browser_outbound_messages(
    messages: &[ChatMessage],
    use_tools: bool,
) -> Vec<ChatMessage> {
    if use_tools {
        messages.to_vec()
    } else {
        messages
            .iter()
            .filter(|message| {
                matches!(message.role.as_str(), "system" | "user" | "assistant")
                    && message.tool_calls.is_none()
                    && message.tool_call_id.is_none()
            })
            .cloned()
            .collect()
    }
}

#[cfg(target_family = "wasm")]
pub async fn load_browser_catalog_for(
    provider: BrowserProvider,
    config: &AiConfig,
) -> Result<BrowserCatalog, String> {
    use wasm_bindgen::prelude::*;
    #[wasm_bindgen]
    extern "C" {
        #[wasm_bindgen(catch, js_name = ibisOfficeAiModels)]
        fn ai_models_js(copilot_token: &str) -> Result<js_sys::Promise, JsValue>;
        #[wasm_bindgen(catch, js_name = ibisOfficeGoogleAiModels)]
        fn google_ai_models_js() -> Result<js_sys::Promise, JsValue>;
        #[wasm_bindgen(catch, js_name = ibisOfficeAiDirectModels)]
        fn ai_direct_models_js(
            provider: &str,
            base_url: &str,
            api_key: &str,
        ) -> Result<js_sys::Promise, JsValue>;
    }
    let promise = match provider {
        BrowserProvider::GitHubCopilot => {
            let copilot_token = load_saved_copilot_token();
            ai_models_js(&copilot_token).map_err(js_error)?
        }
        BrowserProvider::GoogleGeminiOAuth => google_ai_models_js().map_err(js_error)?,
        BrowserProvider::OpenAi | BrowserProvider::Gemini | BrowserProvider::Anthropic => {
            let base = if config.base_url.trim().is_empty() {
                provider.default_base_url()
            } else {
                config.base_url.trim()
            };
            ai_direct_models_js(provider.as_str(), base, config.api_key.trim())
                .map_err(js_error)?
        }
    };
    let value = wasm_bindgen_futures::JsFuture::from(promise)
        .await
        .map_err(js_error)?;
    let text = value
        .as_string()
        .ok_or_else(|| "モデル一覧を読めませんでした。".to_string())?;
    let catalog: BrowserCatalog =
        serde_json::from_str(&text).map_err(|_| "モデル一覧を読めませんでした。".to_string())?;
    if provider == BrowserProvider::GitHubCopilot && !catalog.csrf.is_empty() {
        set_browser_csrf(&catalog.csrf);
    }
    cache_browser_catalog(provider, &catalog);
    Ok(catalog)
}

#[cfg(target_family = "wasm")]
pub async fn load_browser_catalog() -> Result<BrowserCatalog, String> {
    load_browser_catalog_for(BrowserProvider::load(), &AiConfig::load_saved()).await
}

#[cfg(target_family = "wasm")]
pub fn abort_browser_stream() {
    use wasm_bindgen::JsCast as _;
    let Ok(fun) = js_sys::Reflect::get(&js_sys::global(), &wasm_bindgen::JsValue::from_str("ibisOfficeAiAbort")) else {
        return;
    };
    if let Ok(fun) = fun.dyn_into::<js_sys::Function>() {
        let _ = fun.call0(&wasm_bindgen::JsValue::NULL);
    }
}

#[cfg(target_family = "wasm")]
fn js_error(err: wasm_bindgen::JsValue) -> String {
    err.as_string()
        .or_else(|| {
            js_sys::Reflect::get(&err, &wasm_bindgen::JsValue::from_str("message"))
                .ok()
                .and_then(|message| message.as_string())
        })
        .unwrap_or_else(|| "ai_failed".to_string())
}

/// Stream a reply from GitHub Copilot (via same-origin Worker) or a user-configured browser API provider.
#[cfg(target_family = "wasm")]
pub async fn stream_chat_completion(
    config: &AiConfig,
    messages: &[ChatMessage],
    tools: Vec<ToolDefinition>,
    on_delta: impl FnMut(&str),
) -> Result<CompletionOutcome, String> {
    stream_browser_chat_completion(BrowserProvider::load(), config, messages, tools, None, on_delta)
        .await
}

#[cfg(target_family = "wasm")]
async fn stream_browser_chat_completion(
    provider: BrowserProvider,
    config: &AiConfig,
    messages: &[ChatMessage],
    tools: Vec<ToolDefinition>,
    purpose: Option<&str>,
    mut on_delta: impl FnMut(&str),
) -> Result<CompletionOutcome, String> {
    use futures::StreamExt as _;
    use wasm_bindgen::prelude::*;
    #[wasm_bindgen]
    extern "C" {
        #[wasm_bindgen(catch, js_name = ibisOfficeAiStream)]
        fn ai_stream_js(
            body: &str,
            csrf: &str,
            on_line: &js_sys::Function,
            copilot_token: &str,
        ) -> Result<js_sys::Promise, JsValue>;
        #[wasm_bindgen(catch, js_name = ibisOfficeGoogleAiStream)]
        fn google_ai_stream_js(
            body: &str,
            on_line: &js_sys::Function,
        ) -> Result<js_sys::Promise, JsValue>;
        #[wasm_bindgen(catch, js_name = ibisOfficeAiDirectStream)]
        fn ai_direct_stream_js(
            provider: &str,
            base_url: &str,
            api_key: &str,
            body: &str,
            on_line: &js_sys::Function,
        ) -> Result<js_sys::Promise, JsValue>;
    }
    let use_tools = !tools.is_empty();
    let outbound = filter_browser_outbound_messages(messages, use_tools);
    let mut payload = serde_json::json!({
        "model": config.model,
        "messages": outbound,
    });
    if provider == BrowserProvider::GoogleGeminiOAuth {
        payload["messages"] = serde_json::json!(gemini_chat_messages(&outbound));
    } else if provider == BrowserProvider::Gemini {
        payload["messages"] = serde_json::json!(gemini_compatible_messages(&outbound));
    }
    if use_tools {
        if matches!(provider, BrowserProvider::GoogleGeminiOAuth | BrowserProvider::Gemini) {
            let normalized: Vec<ToolDefinition> = tools
                .into_iter()
                .map(|mut tool| {
                    tool.function.parameters = crate::ai::chat::gemini_schema(&tool.function.parameters);
                    tool
                })
                .collect();
            payload["tools"] = serde_json::to_value(&normalized).map_err(|_| "invalid_message".to_string())?;
        } else {
            payload["tools"] = serde_json::to_value(&tools).map_err(|_| "invalid_message".to_string())?;
        }
    }
    if let Some(purpose) = purpose {
        payload["purpose"] = serde_json::json!(purpose);
    }
    let body = serde_json::to_string(&payload).map_err(|_| "invalid_message".to_string())?;
    let (tx, mut rx) = futures::channel::mpsc::unbounded::<String>();
    // The closure has to stay alive until the page promise settles. Dropping it
    // earlier unregisters the callback while JavaScript can still call it.
    let mut closure = Some(wasm_bindgen::closure::Closure::wrap(Box::new(move |line: String| {
        let _ = tx.unbounded_send(line);
    }) as Box<dyn FnMut(String)>));
    let on_line_fn: &js_sys::Function = closure.as_ref().expect("closure").as_ref().unchecked_ref();
    let promise = match provider {
        BrowserProvider::GitHubCopilot => {
            let csrf = browser_csrf();
            let copilot_token = load_saved_copilot_token();
            if csrf.is_empty() && copilot_token.is_empty() {
                return Err("login_required".to_string());
            }
            ai_stream_js(&body, &csrf, on_line_fn, &copilot_token).map_err(js_error)?
        }
        BrowserProvider::GoogleGeminiOAuth => {
            google_ai_stream_js(&body, on_line_fn).map_err(js_error)?
        }
        BrowserProvider::OpenAi | BrowserProvider::Gemini | BrowserProvider::Anthropic => {
            let base = if config.base_url.trim().is_empty() {
                provider.default_base_url()
            } else {
                config.base_url.trim()
            };
            ai_direct_stream_js(provider.as_str(), base, config.api_key.trim(), &body, on_line_fn)
                .map_err(js_error)?
        }
    };
    let mut request = wasm_bindgen_futures::JsFuture::from(promise);
    let mut parser = SseStreamParser::default();
    let mut failed: Option<String> = None;
    loop {
        match futures::future::select(request, rx.next()).await {
            futures::future::Either::Left((result, _)) => {
                if let Err(err) = result
                    && failed.is_none()
                {
                    failed = Some(js_error(err));
                }
                drop(closure.take());
                while let Some(line) = rx.next().await {
                    if failed.is_some() {
                        continue;
                    }
                    if let Err(err) = accept_sse_line(&mut parser, &line, &mut on_delta) {
                        failed = Some(err);
                    }
                }
                break;
            }
            futures::future::Either::Right((line, next_request)) => {
                request = next_request;
                let Some(line) = line else { break };
                if failed.is_none()
                    && let Err(err) = accept_sse_line(&mut parser, &line, &mut on_delta)
                {
                    failed = Some(err);
                    abort_browser_stream();
                }
            }
        }
    }
    drop(closure.take());
    if let Some(err) = failed {
        return Err(err);
    }
    let mut outcome = parser.into_outcome();
    if !use_tools {
        outcome.tool_calls.clear();
    }
    Ok(outcome)
}

#[cfg(target_family = "wasm")]
fn accept_sse_line(parser: &mut SseStreamParser, line: &str, on_delta: &mut impl FnMut(&str)) -> Result<(), String> {
    match parser.feed_line(line)? {
        Some(SseEvent::TextDelta(delta)) => on_delta(&delta),
        Some(SseEvent::Done) | None => {}
    }
    Ok(())
}

/// Extract bounded UTF-8 prefix and suffix slices around a 0-based `(line, character)` cursor.
#[cfg(test)]
pub(crate) fn slice_prefix_suffix(text: &str, cursor_line: usize, cursor_col: usize) -> (String, String) {
    let mut byte_offset = text.len();
    let mut current_line = 0usize;
    let mut line_start = 0usize;
    for (idx, ch) in text.char_indices() {
        if current_line == cursor_line {
            line_start = idx;
            break;
        }
        if ch == '\n' {
            current_line += 1;
            line_start = idx + 1;
        }
    }
    if current_line == cursor_line || line_start <= text.len() {
        let rest = &text[line_start.min(text.len())..];
        let mut col = 0usize;
        let mut found = false;
        for (rel, ch) in rest.char_indices() {
            if col == cursor_col || ch == '\n' {
                byte_offset = line_start + rel;
                found = true;
                break;
            }
            col += 1;
        }
        if !found {
            byte_offset = text.len();
        }
    }

    slice_prefix_suffix_by_offset(text, byte_offset)
}

pub(crate) fn slice_prefix_suffix_by_offset(text: &str, byte_offset: usize) -> (String, String) {
    let mut byte_offset = byte_offset.min(text.len());
    while byte_offset > 0 && !text.is_char_boundary(byte_offset) {
        byte_offset -= 1;
    }

    let before = &text[..byte_offset];
    let after = &text[byte_offset..];
    let prefix: String = before
        .chars()
        .rev()
        .take(1200)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    let suffix: String = after.chars().take(400).collect();
    (prefix, suffix)
}

pub(crate) fn build_inline_completion_messages(prefix: &str, suffix: &str) -> Vec<ChatMessage> {
    let prompt = format!(
        "あなたは Markdown 文書作成の先読み補完アシスタントです。\n\
         次の <prefix> の直後（カーソル位置）に続く自然な日本語または Markdown の続きを 1〜2 文（最大 120 文字程度）だけ出力してください。\n\
         制約:\n\
         - 補完テキスト本体のみを出力し、説明・挨拶・前後を囲む ``` は絶対に出力しないこと。\n\
         - <prefix> の末尾に続く文字から始め、重複させないこと。\n\n\
         <prefix>\n{prefix}\n</prefix>\n\
         <suffix>\n{suffix}\n</suffix>"
    );
    vec![ChatMessage::user(prompt)]
}

pub(crate) fn clean_inline_suggestion(raw: &str) -> String {
    let trimmed = raw.trim_matches(|c| c == '\r' || c == '\n');
    let without_fence = trimmed
        .strip_prefix("```markdown")
        .or_else(|| trimmed.strip_prefix("```md"))
        .or_else(|| trimmed.strip_prefix("```"))
        .map(|s| s.trim_start_matches(|c| c == '\r' || c == '\n'))
        .unwrap_or(trimmed);
    let without_end = without_fence.strip_suffix("```").unwrap_or(without_fence);
    without_end.trim_end().chars().take(200).collect()
}

#[cfg(target_family = "wasm")]
pub(crate) async fn complete_inline_suggestion(prefix: &str, suffix: &str) -> Result<String, String> {
    let provider = BrowserProvider::load();
    let saved = AiConfig::load_saved();
    let copilot_token = load_saved_copilot_token();
    let catalog = match cached_browser_catalog(provider) {
        Some(c)
            if !c.models.is_empty()
                && (provider != BrowserProvider::GitHubCopilot
                    || !browser_csrf().is_empty()
                    || !copilot_token.is_empty()) =>
        {
            Some(c)
        }
        _ => match load_browser_catalog_for(provider, &saved).await {
            Ok(c) => Some(c),
            Err(err) => {
                if matches!(provider, BrowserProvider::GitHubCopilot | BrowserProvider::GoogleGeminiOAuth)
                    || saved.model.trim().is_empty()
                {
                    return Err(err);
                }
                None
            }
        },
    };

    if let Some(c) = &catalog
        && c.models.is_empty()
        && let Some(err) = &c.error
    {
        return Err(match c.detail.as_deref().filter(|d| !d.is_empty()) {
            Some(d) => format!("{err}: {d}"),
            None => err.clone(),
        });
    }

    let model = if let Some(c) = &catalog {
        let saved_ok = !saved.model.trim().is_empty()
            && c.models.iter().any(|m| m.key == saved.model.trim());
        if saved_ok {
            saved.model.trim().to_string()
        } else if let Some(comp) = c
            .completion_model
            .as_deref()
            .filter(|id| c.models.iter().any(|m| m.key == *id))
        {
            comp.to_string()
        } else if let Some(fast) = c.models.iter().find(|m| m.fast) {
            fast.key.clone()
        } else if let Some(def) = c
            .default_model
            .as_deref()
            .filter(|id| c.models.iter().any(|m| m.key == *id))
        {
            def.to_string()
        } else if let Some(first) = c.models.first() {
            first.key.clone()
        } else if !saved.model.trim().is_empty() {
            saved.model.trim().to_string()
        } else {
            return Err("copilot_unavailable".to_string());
        }
    } else if !saved.model.trim().is_empty() {
        saved.model.trim().to_string()
    } else {
        return Err("invalid_model".to_string());
    };

    let config = AiConfig {
        base_url: saved.base_url,
        model,
        api_key: saved.api_key,
    };
    let messages = build_inline_completion_messages(prefix, suffix);
    let mut collected = String::new();
    let outcome = stream_browser_chat_completion(
        provider,
        &config,
        &messages,
        Vec::new(),
        Some("completion"),
        |delta| {
            collected.push_str(delta);
        },
    )
    .await?;
    let text = if collected.is_empty() { outcome.content } else { collected };
    Ok(clean_inline_suggestion(&text))
}

#[cfg(not(target_family = "wasm"))]
pub(crate) async fn complete_inline_suggestion(prefix: &str, suffix: &str) -> Result<String, String> {
    let mut connection = ConnectionChoice::Auto.load()?;
    connection.check_connection_with_preference(true)?;
    let messages = build_inline_completion_messages(prefix, suffix);
    let mut collected = String::new();
    let outcome = stream_chat_completion(&connection, &messages, Vec::new(), |delta| {
        collected.push_str(delta);
    })
    .await?;
    let text = if collected.is_empty() { outcome.content } else { collected };
    Ok(clean_inline_suggestion(&text))
}

pub(crate) fn percent_encode_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*b as char);
            }
            _ => {
                out.push_str(&format!("%{:02X}", b));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn gemini_uses_standard_environment_and_google_endpoint() {
        let saved = AiConfig {
            base_url: DEFAULT_BASE_URL.into(),
            model: DEFAULT_MODEL.into(),
            api_key: "stored-openai-key".into(),
        };
        let env = |name: &str| match name {
            "GEMINI_API_KEY" => Some("gemini-key".into()),
            "GEMINI_MODEL" => Some("gemini-example".into()),
            "OPENAI_API_KEY" => Some("openai-key".into()),
            _ => None,
        };
        let connection = ConnectionChoice::Gemini.resolve(&saved, env).unwrap();
        assert_eq!(connection.config.api_key, "gemini-key");
        assert_eq!(connection.caption(), ("Google Gemini（環境変数）".into(), "gemini-example".into()));
        assert_eq!(connection.endpoint(), Some("generativelanguage.googleapis.com"));
        assert!(ConnectionChoice::Gemini.resolve(&saved, |_| None).is_err());
    }

    #[test]
    fn google_catalog_honors_the_worker_default_model() {
        let catalog: BrowserCatalog = serde_json::from_value(serde_json::json!({
            "models": [
                {"key": "gemini-3.8-flash", "label": "Gemini 3.8 Flash", "fast": true},
                {"key": "gemini-3.5-flash-lite", "label": "Gemini 3.5 Flash-Lite", "fast": true},
            ],
            "default_model": "gemini-3.5-flash-lite",
            "completion_model": "gemini-3.5-flash-lite",
        })).unwrap();
        assert_eq!(catalog.default_model.as_deref(), Some("gemini-3.5-flash-lite"));
        assert_eq!(catalog.completion_model, catalog.default_model);
        assert_ne!(catalog.default_model.as_deref(), Some(catalog.models[0].key.as_str()));
    }

    #[test]
    fn google_gemini_oauth_provider_parses_and_explains_errors() {
        assert_eq!(BrowserProvider::parse("google-gemini-oauth"), BrowserProvider::GoogleGeminiOAuth);
        assert_eq!(BrowserProvider::parse("google"), BrowserProvider::GoogleGeminiOAuth);
        assert_eq!(BrowserProvider::GoogleGeminiOAuth.as_str(), "google-gemini-oauth");
        assert!(explain_ai_error("google_login_required").contains("Google"));
        assert!(explain_ai_error("gemini_scope_required").contains("Gemini"));
    }

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn google_oauth_chat_base_resolves_to_worker_completions_url() {
        let config = AiConfig {
            base_url: crate::mobile_google::CHAT_BASE.into(),
            model: "gemini-3.5-flash-lite".into(),
            api_key: "session-id".into(),
        };
        assert_eq!(
            config.completions_url(),
            crate::mobile_google::CHAT_COMPLETIONS_URL
        );
        assert_eq!(
            config.completions_url(),
            "https://docs.sorane.dev/api/google/mobile/chat/completions"
        );
    }

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn standard_openai_base_uses_the_environment_key_instead_of_the_gui_key() {
        let saved = AiConfig {
            base_url: String::new(),
            model: DEFAULT_MODEL.into(),
            api_key: "stored-openai-key".into(),
        };
        let connection = ConnectionChoice::OpenAi.resolve(&saved, |name| match name {
            "OPENAI_BASE_URL" => Some("https://gateway.example/v1".into()),
            "OPENAI_API_KEY" => Some("gateway-key".into()),
            _ => None,
        }).unwrap();
        assert_eq!(connection.endpoint(), Some("gateway.example"));
        assert_eq!(connection.config.api_key, "gateway-key");
    }

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn explicit_connection_choice_overrides_automatic_environment_selection() {
        let saved = AiConfig {
            base_url: DEFAULT_BASE_URL.into(),
            model: DEFAULT_MODEL.into(),
            api_key: "stored-openai-key".into(),
        };
        let env = |name: &str| match name {
            "IBIS_AI_PROVIDER" => Some("openai".into()),
            "ANTHROPIC_API_KEY" => Some("anthropic-key".into()),
            "ANTHROPIC_MODEL" => Some("claude-model".into()),
            "AWS_BEARER_TOKEN_BEDROCK" => Some("bedrock-key".into()),
            "AWS_REGION" => Some("ap-northeast-1".into()),
            _ => None,
        };
        let claude = ConnectionChoice::Claude.resolve(&saved, env).unwrap();
        assert!(claude.provider == Provider::Anthropic);
        assert_eq!(claude.config.api_key, "anthropic-key");
        let profile = ConnectionChoice::BedrockProfile
            .resolve(&saved, env)
            .unwrap();
        assert!(matches!(profile.provider, Provider::BedrockProfile { .. }));
        assert!(profile.config.api_key.is_empty());
        let key = ConnectionChoice::BedrockKey.resolve(&saved, env).unwrap();
        assert!(key.provider == Provider::Bedrock);
        assert_eq!(key.config.api_key, "bedrock-key");
    }

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn gpt_62_uses_responses_on_openai_and_keeps_compatible_endpoints() {
        let mut config = AiConfig {
            base_url: "https://api.openai.com/v1/chat/completions".into(),
            model: "gpt-6.2-sol".into(),
            api_key: String::new(),
        };
        assert_eq!(
            openai_responses_url(&config).as_deref(),
            Some("https://api.openai.com/v1/responses")
        );
        config.base_url = "http://localhost:11434/v1".into();
        assert!(openai_responses_url(&config).is_none());
        assert!(responses_required(
            "HTTP 400: Function tools with reasoning_effort are not supported. Use /v1/responses."
        ));
        assert!(!responses_required(
            "HTTP 400: Unrecognized reasoning_effort"
        ));
        config.base_url.push_str("/responses");
        assert_eq!(
            openai_responses_url(&config).as_deref(),
            Some(config.base_url.as_str())
        );
    }

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn responses_replays_reasoning_and_tool_outputs_without_server_storage() {
        use serde_json::json;

        let mut outcome = CompletionOutcome::default();
        let mut visible = String::new();
        let completed = json!({
            "type": "response.completed",
            "response": {"output": [
                {"type": "reasoning", "id": "rs_1", "summary": [], "encrypted_content": "encrypted"},
                {"type": "function_call", "id": "fc_1", "call_id": "call_1",
                    "name": "search_egov_law", "arguments": "{\"keyword\":\"磁気ディスク\"}", "status": "completed"}
            ]}
        });
        accept_responses_line(
            &mut outcome,
            &format!("data: {completed}"),
            &mut |_| panic!(),
        )
        .unwrap();
        assert!(outcome.received_done);
        assert_eq!(outcome.tool_calls[0].function.name, "search_egov_law");

        let request = responses_request(
            "gpt-6.2-sol",
            &[
                ChatMessage::system("instructions"),
                ChatMessage::user("search"),
                outcome.assistant_message(),
                ChatMessage::tool_result("call_1", "e-Gov result"),
            ],
            vec![ToolDefinition {
                kind: "function",
                function: ToolFunctionDef {
                    name: "search_egov_law".into(),
                    description: "Search".into(),
                    parameters: json!({"type":"object"}),
                },
            }],
        );
        assert_eq!(request["store"], false);
        assert!(request.get("reasoning_effort").is_none());
        assert_eq!(request["tools"][0]["name"], "search_egov_law");
        assert_eq!(request["input"][0]["role"], "developer");
        assert_eq!(request["input"][2]["encrypted_content"], "encrypted");
        assert_eq!(request["input"][3]["type"], "function_call");
        assert_eq!(
            request["input"][4],
            json!({
                "type": "function_call_output", "call_id": "call_1", "output": "e-Gov result"
            })
        );

        let mut final_outcome = CompletionOutcome::default();
        accept_responses_line(
            &mut final_outcome,
            r#"data: {"type":"response.output_text.delta","delta":"見つかりました。"}"#,
            &mut |delta| visible.push_str(delta),
        )
        .unwrap();
        assert_eq!(visible, "見つかりました。");
        assert!(
            accept_responses_line(
                &mut final_outcome,
                r#"data: {"type":"response.incomplete"}"#,
                &mut |_| {},
            )
            .is_err()
        );
        assert!(!final_outcome.received_done);
    }

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn explicit_bedrock_configuration_does_not_use_saved_openai_values() {
        let saved = AiConfig {
            base_url: "https://example.com/v1".into(),
            model: "saved-model".into(),
            api_key: "saved-key".into(),
        };
        let env = |name: &str| match name {
            "IBIS_AI_PROVIDER" => Some("bedrock".into()),
            "AWS_DEFAULT_REGION" => Some("us-east-1".into()),
            "AWS_BEARER_TOKEN_BEDROCK" => Some("bedrock-key".into()),
            "IBIS_BEDROCK_MODEL_ID" => Some("global.anthropic.test-model".into()),
            _ => None,
        };
        let (provider, config) = Provider::resolve(&saved, env).unwrap();
        assert!(provider == Provider::Bedrock);
        assert_eq!(
            config.base_url,
            "https://bedrock-runtime.us-east-1.amazonaws.com/anthropic/v1"
        );
        assert_eq!(config.model, "global.anthropic.test-model");
        assert_eq!(config.api_key, "bedrock-key");
        let (_, config) = Provider::resolve(&saved, |name| {
            (name == "ANTHROPIC_API_KEY").then(|| "different-key".into())
        })
        .unwrap();
        assert_eq!(config.api_key, "saved-key");
    }

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn claude_code_bedrock_environment_selects_the_standard_model() {
        use crate::ai::connection::Service;
        let claude_env = |name: &str| (name == "CLAUDE_CODE_USE_BEDROCK").then(|| "1".into());
        assert!(env_overrides_connection(None, claude_env));
        assert!(env_overrides_connection(Some(Service::OpenAi), claude_env));
        assert!(!env_overrides_connection(Some(Service::Bedrock), claude_env));
        assert!(env_overrides_connection(Some(Service::Bedrock), |name| {
            if name == "IBIS_AI_PROVIDER" { Some("openai".into()) } else { claude_env(name) }
        }));

        let saved = AiConfig {
            base_url: "https://api.openai.com/v1".into(),
            model: "saved-model".into(),
            api_key: "saved-key".into(),
        };
        let (provider, config) = Provider::resolve(&saved, |name| match name {
            "CLAUDE_CODE_USE_BEDROCK" => Some("1".into()),
            "ANTHROPIC_MODEL" => Some("global.anthropic.test-model".into()),
            "IBIS_AI_MODEL" | "IBIS_BEDROCK_MODEL_ID" => Some("legacy-model".into()),
            _ => None,
        })
        .unwrap();
        assert!(provider == Provider::BedrockProfile { profile: None, region: None });
        assert_eq!(config.model, "global.anthropic.test-model");
        assert!(config.api_key.is_empty());

        let (provider, config) = Provider::resolve(&saved, |name| match name {
            "IBIS_AI_PROVIDER" => Some("anthropic".into()),
            "CLAUDE_CODE_USE_BEDROCK" => Some("1".into()),
            "ANTHROPIC_API_KEY" => Some("claude-key".into()),
            "ANTHROPIC_DEFAULT_MODEL" => Some("claude-default".into()),
            _ => None,
        })
        .unwrap();
        assert!(provider == Provider::Anthropic);
        assert_eq!(config.model, "claude-default");
    }

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn bedrock_model_can_select_aws_profile_auth_without_a_token() {
        let saved = AiConfig {
            base_url: String::new(),
            model: String::new(),
            api_key: String::new(),
        };
        let (provider, config) = Provider::resolve(&saved, |name| match name {
            "IBIS_BEDROCK_MODEL_ID" => Some("global.anthropic.test-model".into()),
            "AWS_PROFILE" => Some("bedrock-sso".into()),
            _ => None,
        })
        .unwrap();
        assert!(provider == Provider::BedrockProfile { profile: None, region: None });
        assert_eq!(config.model, "global.anthropic.test-model");
        assert!(config.api_key.is_empty());
    }

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn bedrock_profile_config_resolves_saved_profile_region_and_model() {
        let saved = AiConfig {
            base_url: String::new(),
            model: String::new(),
            api_key: String::new(),
        };
        let bedrock = BedrockProfileConfig {
            profile: "work-sso".into(),
            region: "ap-northeast-1".into(),
            model: "us.anthropic.claude-sonnet-4-5-20250929-v1:0".into(),
        };
        let (provider, config) = Provider::resolve_with_bedrock(&saved, &bedrock, |name| {
            (name == "IBIS_AI_PROVIDER").then(|| "bedrock".into())
        })
        .unwrap();
        assert!(
            provider
                == Provider::BedrockProfile {
                    profile: Some("work-sso".into()),
                    region: Some("ap-northeast-1".into()),
                }
        );
        assert_eq!(config.model, "us.anthropic.claude-sonnet-4-5-20250929-v1:0");
        assert!(config.api_key.is_empty());
    }

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn messages_api_round_trips_streamed_tool_calls_and_groups_results() {
        let mut parser = SseStreamParser::default();
        for line in [
            r#"data: {"type":"content_block_delta","delta":{"type":"text_delta","text":"確認します"}}"#,
            r#"data: {"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":"toolu_1","name":"read_cells","input":{}}}"#,
            r#"data: {"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"{\"range\":"}}"#,
            r#"data: {"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"\"A1\"}"}}"#,
            r#"data: {"type":"message_delta","delta":{"stop_reason":"tool_use"}}"#,
            r#"data: {"type":"message_stop"}"#,
        ] {
            parser.feed_messages_line(line).unwrap();
        }
        let outcome = parser.into_outcome();
        assert!(outcome.received_done);
        assert_eq!(outcome.finish_reason.as_deref(), Some("tool_calls"));
        assert_eq!(outcome.content, "確認します");
        let mut calls = outcome.tool_calls;
        let mut second = calls[0].clone();
        second.id = "toolu_2".into();
        calls.push(second);
        let request = messages_request(
            "test-model",
            &[
                ChatMessage::system("instructions"),
                ChatMessage::user("read"),
                ChatMessage::assistant(Some(outcome.content), calls),
                ChatMessage::tool_result("toolu_1", "result 1"),
                ChatMessage::tool_result("toolu_2", "result 2"),
            ],
            Vec::new(),
        )
        .unwrap();
        let value: Value = serde_json::from_slice(&request).unwrap();
        assert_eq!(value["system"], "instructions");
        assert_eq!(value["messages"][1]["content"][1]["input"]["range"], "A1");
        assert_eq!(value["messages"][2]["role"], "user");
        assert_eq!(value["messages"][2]["content"].as_array().unwrap().len(), 2);
        assert_eq!(value["messages"][2]["content"][1]["tool_use_id"], "toolu_2");
    }

    #[test]
    fn gemini_compatible_tool_call_replays_the_signature_only_for_gemini() {
        let mut parser = SseStreamParser::default();
        parser.feed_line(r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_1","function":{"name":"open_document","arguments":"{}"},"extra_content":{"google":{"thought_signature":"opaque-signature"}}}]},"finish_reason":"stop"}]}"#).unwrap();
        let outcome = parser.into_outcome();
        let message = outcome.assistant_message();
        let direct = gemini_compatible_messages(std::slice::from_ref(&message));
        assert_eq!(direct[0]["tool_calls"][0]["extra_content"]["google"]["thought_signature"], "opaque-signature");
        let generic = serde_json::to_value(message).unwrap();
        assert!(generic["tool_calls"][0].get("extra_content").is_none());
    }

    #[test]
    fn gemini_stream_parts_survive_the_oauth_round_trip() {
        let mut parser = SseStreamParser::default();
        let parts = serde_json::json!([
            {"text":"確認中","thought":true,"thoughtSignature":"opaque-1"},
            {"functionCall":{"name":"open_document","args":{"name":"sample.jtd"}},"thoughtSignature":"opaque-2"}
        ]);
        parser.feed_line(&format!("data: {}", serde_json::json!({
            "choices": [{"delta": {
                "gemini_parts": parts,
                "tool_calls": [{"index": 0, "id": "call_0", "function": {"name": "open_document", "arguments": "{}"}}]
            }}]
        }))).unwrap();
        let out = parser.into_outcome();
        assert!(out.content.is_empty());
        assert_eq!(out.tool_calls[0].function.name, "open_document");
        let message = out.assistant_message();
        assert_eq!(gemini_chat_messages(std::slice::from_ref(&message))[0]["gemini_parts"], parts);
        assert!(serde_json::to_value(&message).unwrap().get("gemini_parts").is_none());
    }

    #[test]
    fn parses_streaming_text_and_tool_calls() {
        let mut parser = SseStreamParser::default();
        assert_eq!(
            parser
                .feed_line(r#"data: {"choices":[{"delta":{"content":"Hello "},"finish_reason":null}]}"#)
                .unwrap(),
            Some(SseEvent::TextDelta("Hello ".to_string()))
        );
        assert_eq!(
            parser
                .feed_line(r#"data: {"choices":[{"delta":{"content":"world"},"finish_reason":null}]}"#)
                .unwrap(),
            Some(SseEvent::TextDelta("world".to_string()))
        );
        assert_eq!(
            parser
                .feed_line(r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_1","function":{"name":"set_cells","arguments":"{\"edits\":"}}]},"finish_reason":null}]}"#)
                .unwrap(),
            None
        );
        assert_eq!(
            parser
                .feed_line(r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"[]}"}}]},"finish_reason":"tool_calls"}]}"#)
                .unwrap(),
            None
        );
        assert_eq!(parser.feed_line("data: [DONE]").unwrap(), Some(SseEvent::Done));

        let outcome = parser.into_outcome();
        assert_eq!(outcome.content, "Hello world");
        assert_eq!(outcome.finish_reason.as_deref(), Some("tool_calls"));
        assert!(outcome.received_done);
        assert_eq!(outcome.tool_calls.len(), 1);
        assert_eq!(outcome.tool_calls[0].id, "call_1");
        assert_eq!(outcome.tool_calls[0].function.name, "set_cells");
        assert_eq!(outcome.tool_calls[0].function.arguments, r#"{"edits":[]}"#);
    }

    #[test]
    fn browser_messages_drop_old_history_before_the_newest_prompt() {
        let mut prior = vec![ChatMessage::system("ignore")];
        for index in 0..14 {
            prior.push(ChatMessage::user(format!("old {index}")));
            prior.push(ChatMessage::assistant(Some(format!("reply {index}")), Vec::new()));
        }
        prior.push(ChatMessage::tool_result("call", "tool output"));
        let fitted = fit_browser_messages(&prior, "latest".to_string(), 10_000).unwrap();
        assert_eq!(fitted.len(), 12);
        assert_eq!(fitted.last().and_then(|message| message.content.as_deref()), Some("latest"));
        assert!(fitted.iter().all(|message| message.role != "system" && message.role != "tool"));
        assert!(fit_browser_messages(&[], "あ".repeat(9), 8).is_err());
    }

    #[test]
    fn browser_outbound_filter_always_preserves_system_prompt() {
        let msgs = vec![
            ChatMessage::system("You are soraneDocs AI Assistant."),
            ChatMessage::user("一太郎のサンプルを見たい"),
            ChatMessage::assistant(
                None,
                vec![ToolCall {
                    id: "call_1".into(),
                    kind: "function".into(),
                    function: ToolCallFunction {
                        name: "list_vault_and_samples".into(),
                        arguments: "{}".into(),
                    },
                }],
            ),
            ChatMessage::tool_result("call_1", r#"{"samples":[]}"#),
        ];
        let with_tools = filter_browser_outbound_messages(&msgs, true);
        assert_eq!(with_tools.len(), 4);
        assert_eq!(with_tools[0].role, "system");

        let without_tools = filter_browser_outbound_messages(&msgs, false);
        assert_eq!(without_tools.len(), 2);
        assert_eq!(without_tools[0].role, "system");
        assert_eq!(without_tools[1].role, "user");
    }

    #[test]
    fn surfaces_sse_error_envelope() {
        let mut parser = SseStreamParser::default();
        let err = parser
            .feed_line(r#"data: {"error":{"message":"invalid api key"}}"#)
            .unwrap_err();
        assert_eq!(err, "invalid api key");
    }

    #[test]
    fn slice_prefix_suffix_handles_multibyte_utf8_cursor() {
        let text = "# 見出し\nこんにちは世界\n次の行";
        let (prefix, suffix) = slice_prefix_suffix(text, 1, 5);
        assert_eq!(prefix, "# 見出し\nこんにちは");
        assert_eq!(suffix, "世界\n次の行");
    }

    #[test]
    fn slice_prefix_suffix_by_offset_clamps_and_aligns_utf8() {
        let text = "# 見出し\nこんにちは世界";
        let split_at = "# 見出し\nこんにちは".len();
        let (p1, s1) = slice_prefix_suffix_by_offset(text, split_at);
        assert_eq!(p1, "# 見出し\nこんにちは");
        assert_eq!(s1, "世界");

        // Mid-codepoint byte offset snaps back to valid char boundary
        let (p2, s2) = slice_prefix_suffix_by_offset(text, split_at + 1);
        assert_eq!(p2, "# 見出し\nこんにちは");
        assert_eq!(s2, "世界");

        // Out-of-bounds offset clamps to text end
        let (p3, s3) = slice_prefix_suffix_by_offset(text, usize::MAX);
        assert_eq!(p3, text);
        assert_eq!(s3, "");
    }

    #[test]
    fn clean_inline_suggestion_strips_markdown_fences() {
        let raw = "\n```markdown\nこれは補完テキストです。\n```\n";
        assert_eq!(clean_inline_suggestion(raw), "これは補完テキストです。");
    }

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn upstream_connections_map_all_services_and_sealed_keys() {
        use crate::ai::connection::{self, ApiFormat, Connection, Service, Status};

        let _env = connection::tests::isolated("sorane-bridge");

        assert!(has_explicit_provider_env(|n| {
            (n == "OPENAI_API_KEY").then(|| "sk-env".into())
        }));
        assert!(!has_explicit_provider_env(|n| {
            (n == "AWS_PROFILE").then(|| "dev".into())
        }));

        let openai_id = connection::new_id();
        connection::save(&Connection {
            id: openai_id.clone(),
            name: "Work OpenAI".into(),
            service: Service::OpenAi,
            base_url: Service::OpenAi.fixed_url().unwrap().into(),
            env: None,
            status: Status::Untested,
            region: String::new(),
            aws_profile: String::new(),
            api_format: ApiFormat::Auto,
            reasoning: "high".into(),
        });
        connection::save_key(&openai_id, "sk-openai-1");
        connection::set_last_model(&openai_id, "gpt-5.4");
        let openai_conn = connection_from_upstream(&connection::find(&openai_id).unwrap()).unwrap();
        assert!(openai_conn.provider == Provider::OpenAi);
        assert_eq!(openai_conn.config.api_key, "sk-openai-1");
        assert_eq!(openai_conn.config.model, "gpt-5.4");
        assert_eq!(openai_conn.reasoning, Some("high"));
        assert!(openai_conn.is_upstream());
        assert_eq!(openai_conn.upstream_id(), Some(openai_id.as_str()));
        assert_eq!(
            openai_conn.caption(),
            ("Work OpenAI".to_string(), "gpt-5.4".to_string())
        );

        connection::remember_responses(&openai_id);
        let openai_resp = connection_from_upstream(&connection::find(&openai_id).unwrap()).unwrap();
        assert!(openai_resp.provider == Provider::OpenAiResponses);
        assert_eq!(openai_resp.config.base_url, "https://api.openai.com/v1/responses");

        let claude_id = connection::new_id();
        connection::save(&Connection {
            id: claude_id.clone(),
            name: "Claude".into(),
            service: Service::Claude,
            base_url: Service::Claude.fixed_url().unwrap().into(),
            env: None,
            status: Status::Untested,
            region: String::new(),
            aws_profile: String::new(),
            api_format: ApiFormat::default(),
            reasoning: String::new(),
        });
        connection::save_key(&claude_id, "sk-ant-1");
        let claude_conn = connection_from_upstream(&connection::find(&claude_id).unwrap()).unwrap();
        assert!(claude_conn.provider == Provider::Anthropic);
        assert_eq!(claude_conn.config.base_url, "https://api.anthropic.com/v1");
        assert_eq!(claude_conn.config.api_key, "sk-ant-1");

        let gemini_id = connection::new_id();
        connection::save(&Connection {
            id: gemini_id.clone(),
            name: "Gemini".into(),
            service: Service::Gemini,
            base_url: Service::Gemini.fixed_url().unwrap().into(),
            env: None,
            status: Status::Untested,
            region: String::new(),
            aws_profile: String::new(),
            api_format: ApiFormat::default(),
            reasoning: String::new(),
        });
        connection::save_key(&gemini_id, "AIza-test");
        let gemini_conn = connection_from_upstream(&connection::find(&gemini_id).unwrap()).unwrap();
        assert!(gemini_conn.provider == Provider::OpenAi);
        assert_eq!(gemini_conn.config.base_url, GEMINI_BASE_URL);
        assert_eq!(gemini_conn.api_format, ApiFormat::Chat);

        let compat_id = connection::new_id();
        connection::save(&Connection {
            id: compat_id.clone(),
            name: "Local Ollama".into(),
            service: Service::Compat,
            base_url: "http://localhost:11434/v1".into(),
            env: None,
            status: Status::Untested,
            region: String::new(),
            aws_profile: String::new(),
            api_format: ApiFormat::Chat,
            reasoning: String::new(),
        });
        connection::set_last_model(&compat_id, "llama3.3");
        let compat_conn = connection_from_upstream(&connection::find(&compat_id).unwrap()).unwrap();
        assert!(compat_conn.provider == Provider::OpenAi);
        assert_eq!(compat_conn.endpoint(), Some("localhost:11434"));
        assert!(compat_conn.config.api_key.is_empty());

        let bedrock_id = connection::new_id();
        connection::save(&Connection {
            id: bedrock_id.clone(),
            name: "Bedrock Prod".into(),
            service: Service::Bedrock,
            base_url: connection::bedrock_url("ap-northeast-1"),
            env: None,
            status: Status::Untested,
            region: "ap-northeast-1".into(),
            aws_profile: "work-sso".into(),
            api_format: ApiFormat::default(),
            reasoning: String::new(),
        });
        let bedrock_conn = connection_from_upstream(&connection::find(&bedrock_id).unwrap()).unwrap();
        assert!(
            bedrock_conn.provider
                == Provider::BedrockConverse {
                    base_url: "https://bedrock-runtime.ap-northeast-1.amazonaws.com".into(),
                    region: "ap-northeast-1".into(),
                    aws_profile: "work-sso".into(),
                }
        );
    }

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn bedrock_converse_body_and_stream_round_trip() {
        use std::sync::Arc;
        use crate::ai::aws::AwsSource;
        use crate::ai::client::fake::{FakeAi, Recorded};

        fn aws_event_frame(kind: &str, payload: &str) -> Vec<u8> {
            let mut headers = Vec::new();
            for (name, value) in [(":event-type", kind), (":content-type", "application/json")] {
                headers.push(name.len() as u8);
                headers.extend_from_slice(name.as_bytes());
                headers.push(7);
                headers.extend_from_slice(&(value.len() as u16).to_be_bytes());
                headers.extend_from_slice(value.as_bytes());
            }
            let total = 12 + headers.len() + payload.len() + 4;
            let mut out = Vec::new();
            out.extend_from_slice(&(total as u32).to_be_bytes());
            out.extend_from_slice(&(headers.len() as u32).to_be_bytes());
            out.extend_from_slice(&[0, 0, 0, 0]);
            out.extend_from_slice(&headers);
            out.extend_from_slice(payload.as_bytes());
            out.extend_from_slice(&[0, 0, 0, 0]);
            out
        }

        struct TestAwsSource;
        impl AwsSource for TestAwsSource {
            fn var(&self, name: &str) -> Option<String> {
                match name {
                    "AWS_ACCESS_KEY_ID" => Some("AKIDTEST".into()),
                    "AWS_SECRET_ACCESS_KEY" => Some("SECRET-TEST-KEY".into()),
                    "AWS_SESSION_TOKEN" => Some("TOKEN-TEST".into()),
                    _ => None,
                }
            }

            fn aws_file(&self, _name: &str) -> Option<String> {
                None
            }
        }

        let messages = vec![
            ChatMessage::system("System instruction"),
            ChatMessage::user("Read sheets"),
            ChatMessage::assistant(
                Some("Checking".into()),
                vec![
                    ToolCall {
                        id: "tu-1".into(),
                        kind: "function".into(),
                        function: ToolCallFunction {
                            name: "xlsx_get_cells".into(),
                            arguments: r#"{"sheet":"S1"}"#.into(),
                        },
                    },
                    ToolCall {
                        id: "tu-2".into(),
                        kind: "function".into(),
                        function: ToolCallFunction {
                            name: "xlsx_get_cells".into(),
                            arguments: r#"{"sheet":"S2"}"#.into(),
                        },
                    },
                ],
            ),
            ChatMessage::tool_result("tu-1", r#"{"a":1}"#),
            ChatMessage::tool_result("tu-2", r#"{"b":2}"#),
        ];
        let tools = vec![ToolDefinition {
            kind: "function".into(),
            function: ToolFunctionDef {
                name: "xlsx_get_cells".into(),
                description: "Read sheet cells".into(),
                parameters: serde_json::json!({
                    "type": "object",
                    "properties": {"sheet": {"type": "string"}}
                }),
            },
        }];

        let body_val = bedrock_converse_body(&messages, &tools);
        assert_eq!(body_val["system"][0]["text"], "System instruction");
        assert_eq!(body_val["messages"].as_array().unwrap().len(), 3);
        assert_eq!(body_val["messages"][1]["role"], "assistant");
        assert_eq!(body_val["messages"][2]["role"], "user");
        let tool_results = body_val["messages"][2]["content"].as_array().unwrap();
        assert_eq!(tool_results.len(), 2);
        assert_eq!(tool_results[0]["toolResult"]["toolUseId"], "tu-1");
        assert_eq!(tool_results[1]["toolResult"]["toolUseId"], "tu-2");
        assert_eq!(
            body_val["toolConfig"]["tools"][0]["toolSpec"]["name"],
            "xlsx_get_cells"
        );

        let fake = FakeAi::start_bytes(Arc::new(|_r: &Recorded| {
            let mut out = Vec::new();
            out.extend(aws_event_frame(
                "contentBlockDelta",
                r#"{"contentBlockIndex":0,"delta":{"text":"こん"}}"#,
            ));
            out.extend(aws_event_frame(
                "contentBlockDelta",
                r#"{"contentBlockIndex":0,"delta":{"text":"にちは"}}"#,
            ));
            out.extend(aws_event_frame(
                "contentBlockStart",
                r#"{"contentBlockIndex":1,"start":{"toolUse":{"toolUseId":"tu-1","name":"xlsx_get_cells"}}}"#,
            ));
            out.extend(aws_event_frame(
                "contentBlockDelta",
                r#"{"contentBlockIndex":1,"delta":{"toolUse":{"input":"{\"sheet\":"}}}"#,
            ));
            out.extend(aws_event_frame(
                "contentBlockDelta",
                r#"{"contentBlockIndex":1,"delta":{"toolUse":{"input":"\"S1\"}"}}}"#,
            ));
            out.extend(aws_event_frame("messageStop", r#"{"stopReason":"tool_use"}"#));
            (200, out, vec![])
        }));

        let mut streamed = String::new();
        let outcome = futures::executor::block_on(stream_bedrock_converse_with_source(
            fake.url(),
            "ap-northeast-1".into(),
            String::new(),
            "anthropic.claude-test-v1:0".into(),
            body_val.to_string(),
            TestAwsSource,
            &mut |delta| streamed.push_str(delta),
        ))
        .unwrap();

        assert_eq!(streamed, "こんにちは");
        assert_eq!(outcome.content, "こんにちは");
        assert_eq!(outcome.finish_reason.as_deref(), Some("tool_calls"));
        assert_eq!(outcome.tool_calls.len(), 1);
        assert_eq!(outcome.tool_calls[0].id, "tu-1");
        assert_eq!(outcome.tool_calls[0].function.name, "xlsx_get_cells");
        assert_eq!(outcome.tool_calls[0].function.arguments, r#"{"sheet":"S1"}"#);

        let req = fake.all()[0].clone();
        assert_eq!(req.path, "/model/anthropic.claude-test-v1%3A0/converse-stream");
        let header = |name: &str| {
            req.headers
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(name))
                .map(|(_, v)| v.as_str())
        };
        assert!(header("authorization").is_some_and(|v| v.starts_with("AWS4-HMAC-SHA256 ")));
        assert_eq!(header("x-amz-security-token"), Some("TOKEN-TEST"));
        assert!(header("x-amz-date").is_some());
        assert!(!req.headers.iter().any(|(_, v)| v.contains("SECRET-TEST-KEY")));
    }

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn migrate_legacy_bedrock_settings_creates_upstream_bedrock_connection() {
        use crate::ai::connection::{self, Service};

        let _env = connection::tests::isolated("sorane-bedrock-migrate");
        BedrockProfileConfig {
            profile: "corp-sso".into(),
            region: "ap-northeast-1".into(),
            model: "us.anthropic.claude-sonnet-4-5-20250929-v1:0".into(),
        }
        .save();

        migrate_legacy_bedrock_settings();

        assert_eq!(BedrockProfileConfig::load_saved(), BedrockProfileConfig::default());
        let selected = connection::selected().expect("migrated Bedrock connection is selected");
        assert_eq!(selected.service, Service::Bedrock);
        assert_eq!(selected.aws_profile, "corp-sso");
        assert_eq!(selected.region, "ap-northeast-1");
        assert_eq!(selected.name, "Amazon Bedrock (corp-sso)");
        assert_eq!(
            connection::last_model(&selected.id),
            "us.anthropic.claude-sonnet-4-5-20250929-v1:0"
        );

        // Idempotent when called again on subsequent startups.
        migrate_legacy_bedrock_settings();
        assert_eq!(connection::list().len(), 1);
    }

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn bedrock_converse_check_connection_and_coral_stream_tests() {
        use std::sync::Arc;
        use crate::ai::aws::AwsSource;
        use crate::ai::client::fake::{FakeAi, Recorded};
        use crate::ai::connection::ApiFormat;

        let mut empty_client = NativeConnection {
            provider: Provider::BedrockConverse {
                base_url: String::new(),
                region: "ap-northeast-1".into(),
                aws_profile: "missing-bedrock-test-profile".into(),
            },
            config: AiConfig {
                base_url: String::new(),
                model: "global.anthropic.claude-sonnet-5-5".into(),
                api_key: String::new(),
            },
            display_label: None,
            upstream_id: None,
            api_format: ApiFormat::Chat,
            reasoning: None,
        };
        if let Err(msg) = empty_client.check_connection_with_preference(false) {
            assert!(!msg.contains("エンドポイント URL"), "blank base_url must be filled before check_base_url: {msg}");
        }
        assert_eq!(
            empty_client.config.base_url,
            "https://bedrock-runtime.ap-northeast-1.amazonaws.com"
        );
        assert!(
            matches!(
                &empty_client.provider,
                Provider::BedrockConverse { base_url, .. }
                    if base_url == "https://bedrock-runtime.ap-northeast-1.amazonaws.com"
            ),
            "provider base_url should be populated before credential checks"
        );

        let mut cp_client = NativeConnection {
            provider: Provider::BedrockConverse {
                base_url: "https://bedrock.ap-northeast-1.amazonaws.com".into(),
                region: "ap-northeast-1".into(),
                aws_profile: String::new(),
            },
            config: AiConfig {
                base_url: "https://bedrock.ap-northeast-1.amazonaws.com".into(),
                model: "global.anthropic.claude-sonnet-5-5".into(),
                api_key: String::new(),
            },
            display_label: None,
            upstream_id: None,
            api_format: ApiFormat::Chat,
            reasoning: None,
        };
        let cp_err = cp_client.check_connection_with_preference(false).unwrap_err();
        assert!(cp_err.contains("管理用エンドポイント"), "{cp_err}");
        assert!(cp_err.contains("https://bedrock-runtime.ap-northeast-1.amazonaws.com"), "{cp_err}");

        struct TestAwsSource;
        impl AwsSource for TestAwsSource {
            fn var(&self, name: &str) -> Option<String> {
                match name {
                    "AWS_ACCESS_KEY_ID" => Some("AKIDTEST".into()),
                    "AWS_SECRET_ACCESS_KEY" => Some("SECRET-TEST-KEY".into()),
                    "AWS_SESSION_TOKEN" => Some("TOKEN-TEST".into()),
                    _ => None,
                }
            }
            fn aws_file(&self, _name: &str) -> Option<String> {
                None
            }
        }

        fn aws_event_frame(kind: &str, payload: &str) -> Vec<u8> {
            let mut headers = Vec::new();
            for (name, value) in [(":event-type", kind), (":content-type", "application/json")] {
                headers.push(name.len() as u8);
                headers.extend_from_slice(name.as_bytes());
                headers.push(7);
                headers.extend_from_slice(&(value.len() as u16).to_be_bytes());
                headers.extend_from_slice(value.as_bytes());
            }
            let total = 12 + headers.len() + payload.len() + 4;
            let mut out = Vec::new();
            out.extend_from_slice(&(total as u32).to_be_bytes());
            out.extend_from_slice(&(headers.len() as u32).to_be_bytes());
            out.extend_from_slice(&[0, 0, 0, 0]);
            out.extend_from_slice(&headers);
            out.extend_from_slice(payload.as_bytes());
            out.extend_from_slice(&[0, 0, 0, 0]);
            out
        }

        let stream_cp_err = futures::executor::block_on(stream_bedrock_converse_with_source(
            "https://bedrock.ap-northeast-1.amazonaws.com".into(),
            "ap-northeast-1".into(),
            String::new(),
            "global.anthropic.claude-sonnet-5-5".into(),
            "{}".into(),
            TestAwsSource,
            &mut |_| {},
        ))
        .unwrap_err();
        assert!(stream_cp_err.contains("管理用エンドポイント"), "{stream_cp_err}");

        let coral_90 = r#"{"Output":{"__type":"com.amazon.coral.service#UnknownOperationException"},"Version":"1.0"}"#;
        let fake = FakeAi::start(Arc::new(move |_: &Recorded| (200, coral_90.into(), vec![])));
        let coral_err = futures::executor::block_on(stream_bedrock_converse_with_source(
            fake.url(),
            "ap-northeast-1".into(),
            String::new(),
            "global.anthropic.claude-sonnet-5-5".into(),
            "{}".into(),
            TestAwsSource,
            &mut |_| {},
        ))
        .unwrap_err();
        assert!(coral_err.contains("UnknownOperationException"), "{coral_err}");
        assert!(coral_err.contains("bedrock-runtime.ap-northeast-1.amazonaws.com"), "{coral_err}");

        let ok_stream = {
            let mut out = Vec::new();
            out.extend(aws_event_frame("contentBlockDelta", r#"{"contentBlockIndex":0,"delta":{"text":"retried-ok"}}"#));
            out.extend(aws_event_frame("messageStop", r#"{"stopReason":"end_turn"}"#));
            out
        };
        let retry_fake = FakeAi::start_bytes(Arc::new(move |r: &Recorded| {
            if r.path.contains("/model/anthropic.claude-opus-5-5/") {
                (
                    400,
                    b"{\"message\":\"Invocation of model ID anthropic.claude-opus-5-5 with on-demand throughput isn\xE2\x80\x99t supported.\"}".to_vec(),
                    vec![],
                )
            } else {
                (200, ok_stream.clone(), vec![])
            }
        }));
        let mut streamed = String::new();
        let retried_outcome = futures::executor::block_on(stream_bedrock_converse_with_source(
            retry_fake.url(),
            "ap-northeast-1".into(),
            String::new(),
            "anthropic.claude-opus-5-5".into(),
            "{}".into(),
            TestAwsSource,
            &mut |d| streamed.push_str(d),
        ))
        .unwrap();
        assert_eq!(retried_outcome.content, "retried-ok");

        let fail_fake = FakeAi::start(Arc::new(|r: &Recorded| {
            if r.path.contains("/model/anthropic.claude-opus-5-5/") {
                (
                    400,
                    "Invocation of model ID anthropic.claude-opus-5-5 with on-demand throughput isn\u{2019}t supported."
                        .into(),
                    vec![],
                )
            } else {
                (
                    403,
                    r#"{"message":"AccessDenied to profile"}"#.into(),
                    vec![],
                )
            }
        }));
        let err = futures::executor::block_on(stream_bedrock_converse_with_source(
            fail_fake.url(),
            "ap-northeast-1".into(),
            String::new(),
            "anthropic.claude-opus-5-5".into(),
            "{}".into(),
            TestAwsSource,
            &mut |_| {},
        ))
        .unwrap_err();
        assert!(err.contains("jp.anthropic.claude-opus-5-5"), "{err}");
        assert!(err.contains("HTTP 403"), "{err}");
        assert!(!err.contains("on-demand throughput isn\u{2019}t supported"), "{err}");
    }
}
