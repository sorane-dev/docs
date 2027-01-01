// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork

//! Unified, bounded HTTP transport abstraction for soraneDocs across desktop
//! (`ureq` + `rustls`) and WASM (`fetch`).

#![forbid(unsafe_code)]

#[derive(Debug, Clone)]
pub struct HttpRequest<'a> {
    pub method: &'a str,
    pub url: &'a str,
    pub headers: &'a [(&'a str, &'a str)],
    pub body: Option<&'a [u8]>,
    pub timeout_secs: u64,
    pub max_response_bytes: usize,
}

impl<'a> HttpRequest<'a> {
    pub fn get(url: &'a str) -> Self {
        Self {
            method: "GET",
            url,
            headers: &[],
            body: None,
            timeout_secs: 15,
            max_response_bytes: 1024 * 1024,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpResponse {
    pub status: u16,
    pub body: Vec<u8>,
}

/// Synchronous HTTP transport implemented by desktop clients and mock test doubles.
pub trait SyncHttpTransport {
    fn send(&self, req: &HttpRequest<'_>) -> Result<HttpResponse, String>;
}

/// Percent-encode a single URL query component per RFC 3986 unreserved characters.
pub fn percent_encode_component(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char);
            }
            _ => {
                use std::fmt::Write as _;
                let _ = write!(out, "%{byte:02X}");
            }
        }
    }
    out
}

#[cfg(not(target_family = "wasm"))]
#[derive(Debug, Default, Clone, Copy)]
pub struct UreqTransport;

#[cfg(not(target_family = "wasm"))]
impl SyncHttpTransport for UreqTransport {
    fn send(&self, req: &HttpRequest<'_>) -> Result<HttpResponse, String> {
        use std::io::Read as _;
        use std::time::Duration;

        if !req.url.starts_with("https://") {
            return Err("HTTPS URL のみ許可されています。".into());
        }
        let config = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(req.timeout_secs.max(1))))
            .https_only(true)
            .max_redirects(0)
            .http_status_as_error(false)
            .build();
        let agent: ureq::Agent = config.into();

        let resp = match req.method {
            "GET" => {
                let mut builder = agent.get(req.url);
                for (k, v) in req.headers {
                    builder = builder.header(*k, *v);
                }
                builder.call()
            }
            "POST" => {
                let mut builder = agent.post(req.url);
                for (k, v) in req.headers {
                    builder = builder.header(*k, *v);
                }
                builder.send(req.body.unwrap_or(&[]))
            }
            other => return Err(format!("未対応の HTTP メソッドです: {other}")),
        }
        .map_err(|e| format!("HTTP 通信エラー: {e}"))?;

        let status = resp.status().as_u16();
        let limit = req.max_response_bytes as u64;
        let mut reader = resp.into_body().into_reader().take(limit.saturating_add(1));
        let mut body = Vec::new();
        reader
            .read_to_end(&mut body)
            .map_err(|e| format!("HTTP 応答の読み取りに失敗しました: {e}"))?;
        if body.len() > req.max_response_bytes {
            return Err(format!(
                "HTTP 応答サイズが上限 ({} bytes) を超えました。",
                req.max_response_bytes
            ));
        }
        Ok(HttpResponse { status, body })
    }
}

#[cfg(target_family = "wasm")]
pub async fn wasm_fetch_bytes(url: &str, max_bytes: usize) -> Result<HttpResponse, String> {
    use wasm_bindgen::{JsCast as _, JsValue};
    use wasm_bindgen_futures::JsFuture;

    let global = js_sys::global();
    let fetch_fn = js_sys::Reflect::get(&global, &JsValue::from_str("fetch"))
        .ok()
        .and_then(|v| v.dyn_into::<js_sys::Function>().ok())
        .ok_or_else(|| "ブラウザの fetch API を利用できません。".to_string())?;
    let promise = fetch_fn
        .call1(&global, &JsValue::from_str(url))
        .map_err(|e| format!("HTTP 通信エラー: {e:?}"))?
        .dyn_into::<js_sys::Promise>()
        .map_err(|_| "fetch が Promise を返しませんでした。".to_string())?;
    let response = JsFuture::from(promise)
        .await
        .map_err(|e| format!("HTTP 通信エラー: {e:?}"))?;
    let status = js_sys::Reflect::get(&response, &JsValue::from_str("status"))
        .ok()
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0) as u16;
    if !(200..300).contains(&status) {
        return Ok(HttpResponse {
            status,
            body: Vec::new(),
        });
    }
    let text_fn = js_sys::Reflect::get(&response, &JsValue::from_str("text"))
        .ok()
        .and_then(|v| v.dyn_into::<js_sys::Function>().ok())
        .ok_or_else(|| "応答本文を読み取れませんでした。".to_string())?;
    let text_promise = text_fn
        .call0(&response)
        .map_err(|e| format!("応答読み取りエラー: {e:?}"))?
        .dyn_into::<js_sys::Promise>()
        .map_err(|_| "response.text() が Promise を返しませんでした。".to_string())?;
    let text_val = JsFuture::from(text_promise)
        .await
        .map_err(|e| format!("応答読み取りエラー: {e:?}"))?;
    let text = text_val
        .as_string()
        .ok_or_else(|| "応答本文が文字列ではありません。".to_string())?;
    if text.len() > max_bytes {
        return Err(format!("HTTP 応答が上限 ({max_bytes} bytes) を超えました。"));
    }
    Ok(HttpResponse {
        status,
        body: text.into_bytes(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_unreserved_and_multibyte_query_components() {
        assert_eq!(percent_encode_component("abc-123_~.txt"), "abc-123_~.txt");
        assert_eq!(percent_encode_component("a b&c=d"), "a%20b%26c%3Dd");
        assert_eq!(
            percent_encode_component("磁気"),
            "%E7%A3%81%E6%B0%97"
        );
    }

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn ureq_transport_rejects_non_https_urls() {
        let req = HttpRequest::get("http://example.com/test");
        let err = UreqTransport.send(&req).unwrap_err();
        assert!(err.contains("HTTPS"));
    }
}
