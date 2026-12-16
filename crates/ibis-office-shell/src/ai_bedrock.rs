// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use std::io::Read;
use std::time::Duration;

use base64::Engine as _;

use super::percent_encode_component;
use crate::ai::aws::{self, AwsCredentials, AwsSource, CredentialsError, SystemSource};

pub(super) fn messages_url(region: &str) -> Result<String, String> {
    Ok(format!("{}/anthropic/v1/messages", runtime_url(region)?))
}

fn runtime_url(region: &str) -> Result<String, String> {
    if region.is_empty()
        || !region
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        || region.starts_with('-')
        || region.ends_with('-')
    {
        return Err("AWS リージョンの形式が無効です。".into());
    }
    let suffix = if region.starts_with("cn-") {
        "amazonaws.com.cn"
    } else {
        "amazonaws.com"
    };
    Ok(format!("https://bedrock-runtime.{region}.{suffix}"))
}

fn resolve_profile_credentials(
    profile: Option<&str>,
    region: Option<&str>,
    source: &dyn AwsSource,
) -> Result<(String, AwsCredentials), String> {
    let region = aws::resolve_profile_region(region, profile, source)
        .ok_or_else(|| "AWS_REGION または AWS プロファイルの region を設定してください。".to_string())?;
    runtime_url(&region)?;
    let http = |method: &str, url: &str, headers: &[(String, String)], body: Option<&[u8]>| {
        aws::http_exchange(method, url, headers, body, Duration::from_secs(20))
    };
    let credentials = aws::resolve_for_profile(source, profile, &http, crate::clock::unix_millis() / 1000)
        .map_err(|err| match err {
            CredentialsError::SsoLoginNeeded(p) => format!(
                "AWS SSO セッションの有効期限が切れています（プロファイル: {p}）。設定 > AI の「AWS SSO にサインイン」または aws sso login --profile {p} を実行してください。"
            ),
            CredentialsError::NotFound(p) => format!(
                "AWS プロファイル（{p}）の認証情報を取得できませんでした。~/.aws/credentials または ~/.aws/config を確認してください。"
            ),
            CredentialsError::Network(msg) => {
                format!("AWS 認証情報の取得中に通信エラーが発生しました: {msg}")
            }
        })?;
    Ok((region, credentials))
}

pub(super) fn check_profile(profile: Option<String>, region: Option<String>) -> Result<String, String> {
    resolve_profile_credentials(profile.as_deref(), region.as_deref(), &SystemSource).map(|(region, _)| region)
}

pub(super) fn stream_profile(
    profile: Option<String>,
    region: Option<String>,
    model: &str,
    payload: &[u8],
    emit: impl FnMut(String) -> bool,
) -> Result<(), String> {
    let (region, credentials) = resolve_profile_credentials(profile.as_deref(), region.as_deref(), &SystemSource)?;
    let base_url = runtime_url(&region)?;
    stream_profile_to_base(&base_url, &region, &credentials, model, payload, emit)
}

pub(super) fn format_bedrock_http_error(status: u16, body: &str) -> String {
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(body)
        && let Some(msg) = value.get("message").and_then(|v| v.as_str()).filter(|s| !s.is_empty())
    {
        return format!("Bedrock API エラー (HTTP {status}): {msg}");
    }
    let snippet: String = body.trim().chars().take(300).collect();
    if snippet.is_empty() {
        format!("Bedrock API エラー (HTTP {status})")
    } else {
        format!("Bedrock API エラー (HTTP {status}): {snippet}")
    }
}

fn stream_profile_to_base(
    base_url: &str,
    region: &str,
    credentials: &AwsCredentials,
    model: &str,
    payload: &[u8],
    mut emit: impl FnMut(String) -> bool,
) -> Result<(), String> {
    let checked = crate::ai::connection::check_base_url(base_url)
        .map_err(|_| "Bedrock のエンドポイント URL が無効です。".to_string())?;
    let host = if checked.url.starts_with("https://") {
        checked.host_port.strip_suffix(":443").unwrap_or(&checked.host_port).to_string()
    } else if checked.url.starts_with("http://") {
        checked.host_port.strip_suffix(":80").unwrap_or(&checked.host_port).to_string()
    } else {
        checked.host_port.clone()
    };

    let mut request: serde_json::Value = serde_json::from_slice(payload)
        .map_err(|error| format!("Bedrock のリクエストを読み取れませんでした: {error}"))?;
    let fields = request
        .as_object_mut()
        .ok_or_else(|| "Bedrock のリクエストが JSON オブジェクトではありません。".to_string())?;
    fields.remove("model");
    fields.remove("stream");
    fields.insert("anthropic_version".into(), "bedrock-2023-05-31".into());
    let body_bytes = serde_json::to_vec(&request)
        .map_err(|error| format!("Bedrock のリクエストを構築できませんでした: {error}"))?;

    let client = aws::http_client(Duration::from_secs(180))?;
    enum SendOnce {
        Ok(reqwest::blocking::Response),
        Http(u16, String),
    }
    let send_once = |candidate: &str| -> Result<SendOnce, String> {
        let path = format!("/model/{}/invoke-with-response-stream", percent_encode_component(candidate));
        let url = format!("{}{path}", checked.url.trim_end_matches('/'));
        let amz_date = aws::amz_date(crate::clock::unix_millis() / 1000);
        let signed = aws::sign_v4(
            "POST",
            &host,
            &path,
            "",
            &[
                ("accept", "application/vnd.amazon.eventstream"),
                ("content-type", "application/json"),
                ("x-amzn-bedrock-accept", "application/json"),
            ],
            &body_bytes,
            region,
            "bedrock",
            credentials,
            &amz_date,
        );
        let mut builder = client
            .post(&url)
            .header("Content-Type", "application/json")
            .header("Accept", "application/vnd.amazon.eventstream")
            .header("X-Amzn-Bedrock-Accept", "application/json");
        for (name, value) in &signed {
            builder = builder.header(name.as_str(), value.as_str());
        }
        let response = builder
            .body(body_bytes.clone())
            .send()
            .map_err(|error| format!("Bedrock に接続できませんでした: {error}"))?;
        let status = response.status();
        if status.is_success() {
            Ok(SendOnce::Ok(response))
        } else {
            let err_body = response.text().unwrap_or_default();
            Ok(SendOnce::Http(status.as_u16(), err_body))
        }
    };

    let response = match send_once(model)? {
        SendOnce::Ok(resp) => resp,
        SendOnce::Http(status, err_body) => {
            if status == 400 && aws::is_bedrock_inference_profile_required(400, &err_body) {
                let cands = crate::ai::connection::bedrock_inference_profile_candidates(model, region);
                let mut found = None;
                let mut cand_errors = Vec::new();
                for cand in cands {
                    match send_once(&cand)? {
                        SendOnce::Ok(resp) => {
                            found = Some(resp);
                            break;
                        }
                        SendOnce::Http(s, b) => {
                            cand_errors.push(format!("{cand}: {}", format_bedrock_http_error(s, &b)));
                        }
                    }
                }
                match found {
                    Some(resp) => resp,
                    None if !cand_errors.is_empty() => return Err(cand_errors.join(" / ")),
                    None => return Err(format_bedrock_http_error(status, &err_body)),
                }
            } else {
                return Err(format_bedrock_http_error(status, &err_body));
            }
        }
    };

    let mut reader = std::io::BufReader::new(response);
    while let Some(event) = read_event(&mut reader)? {
        if !emit(format!("data: {event}")) {
            break;
        }
    }
    Ok(())
}

fn read_event(reader: &mut impl Read) -> Result<Option<String>, String> {
    let mut prelude = [0; 12];
    let read_error = |error| format!("Bedrock のイベントストリームを読み取れませんでした: {error}");
    if reader.read(&mut prelude[..1]).map_err(read_error)? == 0 {
        return Ok(None);
    }
    reader.read_exact(&mut prelude[1..]).map_err(read_error)?;
    let word = |bytes: &[u8]| u32::from_be_bytes(bytes.try_into().expect("four bytes"));
    let length = word(&prelude[..4]) as usize;
    let headers = word(&prelude[4..8]) as usize;
    if !(16..=16 * 1024 * 1024).contains(&length)
        || headers > length - 16
        || crc32fast::hash(&prelude[..8]) != word(&prelude[8..])
    {
        return Err("Bedrock のイベントヘッダーが無効です。".into());
    }
    let mut frame = vec![0; length - 12];
    reader.read_exact(&mut frame).map_err(read_error)?;
    let crc_start = frame.len() - 4;
    let mut crc = crc32fast::Hasher::new();
    crc.update(&prelude);
    crc.update(&frame[..crc_start]);
    if crc.finalize() != word(&frame[crc_start..]) {
        return Err("Bedrock のイベントのチェックサムが一致しません。".into());
    }
    let wrapper: serde_json::Value = serde_json::from_slice(&frame[headers..crc_start])
        .map_err(|_| "Bedrock のイベントが無効です。".to_string())?;
    let encoded = wrapper["bytes"].as_str().ok_or_else(|| {
        wrapper["message"]
            .as_str()
            .unwrap_or("Bedrock から推論エラーが返りました。")
            .to_string()
    })?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .map_err(|_| "Bedrock のイベントを復号できませんでした。".to_string())?;
    String::from_utf8(bytes)
        .map(Some)
        .map_err(|_| "Bedrock のイベントが有効な UTF-8 ではありません。".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encode_test_event(event: &str) -> Vec<u8> {
        let body = serde_json::json!({
            "bytes": base64::engine::general_purpose::STANDARD.encode(event)
        })
        .to_string();
        let mut frame = Vec::new();
        frame.extend((16 + body.len() as u32).to_be_bytes());
        frame.extend(0u32.to_be_bytes());
        frame.extend(crc32fast::hash(&frame).to_be_bytes());
        frame.extend(body.as_bytes());
        frame.extend(crc32fast::hash(&frame).to_be_bytes());
        frame
    }

    #[test]
    fn decodes_bedrock_event_frames_and_rejects_corruption() {
        let event = r#"{"type":"message_stop"}"#;
        let mut frame = encode_test_event(event);
        assert_eq!(
            read_event(&mut frame.as_slice()).unwrap().as_deref(),
            Some(event)
        );
        frame[12] ^= 1;
        assert!(read_event(&mut frame.as_slice()).is_err());
    }

    #[test]
    fn stream_profile_to_base_signs_and_decodes_events() {
        use crate::ai::client::fake::{FakeAi, Recorded};
        use std::sync::Arc;

        let mut payload_bytes = encode_test_event(r#"{"type":"content_block_delta","delta":{"type":"text_delta","text":"OK"}}"#);
        payload_bytes.extend(encode_test_event(r#"{"type":"message_stop"}"#));
        let fake = FakeAi::start_bytes(Arc::new(move |_: &Recorded| (200, payload_bytes.clone(), vec![])));
        let creds = AwsCredentials {
            access_key: "AKIDBEDROCK".into(),
            secret_key: "SECRET-NEVER-LEAK".into(),
            session_token: Some("SESS-TOKEN".into()),
        };
        let req_payload = br#"{"model":"ignored","stream":true,"max_tokens":16,"messages":[]}"#;
        let mut events = Vec::new();
        stream_profile_to_base(
            &fake.url(),
            "ap-northeast-1",
            &creds,
            "anthropic.claude-test:0",
            req_payload,
            |line| {
                events.push(line);
                true
            },
        )
        .unwrap();

        assert_eq!(
            events,
            vec![
                r#"data: {"type":"content_block_delta","delta":{"type":"text_delta","text":"OK"}}"#,
                r#"data: {"type":"message_stop"}"#,
            ]
        );
        let rec = &fake.all()[0];
        assert_eq!(rec.path, "/model/anthropic.claude-test%3A0/invoke-with-response-stream");
        let sent_json: serde_json::Value = serde_json::from_str(&rec.body).unwrap();
        assert!(sent_json.get("model").is_none());
        assert!(sent_json.get("stream").is_none());
        assert_eq!(sent_json["anthropic_version"], "bedrock-2023-05-31");
        assert!(rec.headers.iter().any(|(k, v)| k.eq_ignore_ascii_case("authorization") && v.contains("SignedHeaders=accept;content-type;host;x-amz-date;x-amz-security-token;x-amzn-bedrock-accept")));
        assert!(rec.headers.iter().any(|(k, v)| k.eq_ignore_ascii_case("x-amz-security-token") && v == "SESS-TOKEN"));
        assert!(!rec.headers.iter().any(|(_, v)| v.contains("SECRET-NEVER-LEAK")) && !rec.body.contains("SECRET-NEVER-LEAK"));
    }

    #[test]
    fn stream_profile_to_base_retries_inference_profile_on_demand_error() {
        use crate::ai::client::fake::{FakeAi, Recorded};
        use std::sync::Arc;

        let ok_bytes = encode_test_event(r#"{"type":"content_block_delta","delta":{"type":"text_delta","text":"retried"}}"#);
        let fake = FakeAi::start_bytes(Arc::new(move |r: &Recorded| {
            if r.path.contains("/model/anthropic.claude-opus-5-5/") {
                (
                    400,
                    "Invocation of model ID anthropic.claude-opus-5-5 with on-demand throughput isn\u{2019}t supported. Retry with an inference profile."
                        .into(),
                    vec![],
                )
            } else {
                (200, ok_bytes.clone(), vec![])
            }
        }));
        let creds = AwsCredentials {
            access_key: "AKIDRETRY".into(),
            secret_key: "SECRET-RETRY".into(),
            session_token: None,
        };
        let req_payload = br#"{"model":"ignored","stream":true,"max_tokens":16,"messages":[]}"#;
        let mut events = Vec::new();
        stream_profile_to_base(
            &fake.url(),
            "ap-northeast-1",
            &creds,
            "anthropic.claude-opus-5-5",
            req_payload,
            |line| {
                events.push(line);
                true
            },
        )
        .unwrap();
        assert_eq!(
            events,
            vec![r#"data: {"type":"content_block_delta","delta":{"type":"text_delta","text":"retried"}}"#]
        );
        let paths: Vec<String> = fake.all().into_iter().map(|r| r.path).collect();
        assert_eq!(
            paths,
            vec![
                "/model/anthropic.claude-opus-5-5/invoke-with-response-stream",
                "/model/jp.anthropic.claude-opus-5-5/invoke-with-response-stream",
            ]
        );
    }
}
