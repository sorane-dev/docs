// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork

//! Sans-I/O e-Gov Law API v2 client for searching historical statutes and
//! fetching versioned XML bodies over [`sorane_http::SyncHttpTransport`] or WASM fetch.

#![forbid(unsafe_code)]

use base64::Engine as _;
use serde::Deserialize;
use serde_json::Value;
use sorane_http::{HttpRequest, SyncHttpTransport, percent_encode_component};

pub const EGOV_API: &str = "https://laws.e-gov.go.jp/api/2";
#[cfg(target_family = "wasm")]
const EGOV_WEB_PROXY: &str = "/api/egov-law";

#[derive(Debug, Clone, Deserialize)]
pub struct SearchEgovLawQuery {
    pub keyword: String,
    pub as_of: String,
    pub limit: Option<u32>,
    pub offset: Option<u32>,
}

/// A versioned statute and its decoded e-Gov XML body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EgovLaw {
    pub law_id: String,
    pub title: String,
    pub revision: String,
    pub source_url: String,
    pub xml: String,
}

pub fn egov_revision_url(revision: &str) -> String {
    format!(
        "{EGOV_API}/law_data/{}?response_format=xml",
        percent_encode_component(revision)
    )
}

pub fn valid_egov_date(date: &str) -> bool {
    let [year, month, day]: [&str; 3] = match date.split('-').collect::<Vec<_>>().try_into() {
        Ok(parts) => parts,
        Err(_) => return false,
    };
    if year.len() != 4
        || month.len() != 2
        || day.len() != 2
        || ![year, month, day]
            .iter()
            .all(|part| part.bytes().all(|b| b.is_ascii_digit()))
    {
        return false;
    }
    let (Ok(y), Ok(m), Ok(d)) = (year.parse::<i32>(), month.parse::<u8>(), day.parse::<u8>())
    else {
        return false;
    };
    if y <= 0 || !(1..=12).contains(&m) || d == 0 {
        return false;
    }
    let leap = (y % 4 == 0 && y % 100 != 0) || (y % 400 == 0);
    let max_day = match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return false,
    };
    d <= max_day
}

pub fn validate_search_args(query: &SearchEgovLawQuery) -> Result<(String, String, u32, u32), String> {
    let keyword = query.keyword.trim();
    let date = query.as_of.trim();
    let limit = query.limit.unwrap_or(8);
    let offset = query.offset.unwrap_or(0);
    if keyword.is_empty() || keyword.chars().count() > 200 {
        return Err("検索語は1文字以上200文字以下で指定してください。".into());
    }
    if !valid_egov_date(date) {
        return Err("基準日を実在する日付で YYYY-MM-DD 形式で指定してください。".into());
    }
    if !(1..=20).contains(&limit) || offset > i32::MAX as u32 {
        return Err("limit は1から20、offset は0から2147483647で指定してください。".into());
    }
    Ok((keyword.to_string(), date.to_string(), limit, offset))
}

pub fn parse_egov_search(raw: &[u8], date: &str, keyword: &str) -> Result<Value, String> {
    use serde_json::json;

    #[derive(Deserialize)]
    struct Page {
        total_count: u64,
        next_offset: Option<u32>,
        items: Vec<Item>,
    }
    #[derive(Deserialize)]
    struct Item {
        law_info: Law,
        revision_info: Revision,
        sentences: Vec<Sentence>,
    }
    #[derive(Deserialize)]
    struct Law {
        law_id: String,
        law_num: String,
    }
    #[derive(Deserialize)]
    struct Revision {
        law_revision_id: String,
        law_title: String,
        amendment_enforcement_date: Option<String>,
    }
    #[derive(Deserialize)]
    struct Sentence {
        position: String,
        text: String,
    }

    let page: Page = serde_json::from_slice(raw)
        .map_err(|e| format!("e-Gov 法令検索の応答を読み取れませんでした: {e}"))?;
    let results: Vec<_> = page
        .items
        .into_iter()
        .map(|item| {
            let excerpts: Vec<_> = item
                .sentences
                .into_iter()
                .map(|sentence| {
                    json!({
                        "position": sentence.position,
                        "excerpt": sentence.text.replace("<span>", "").replace("</span>", ""),
                    })
                })
                .collect();
            json!({
                "law_id": item.law_info.law_id,
                "law_num": item.law_info.law_num,
                "law_title": item.revision_info.law_title,
                "law_revision_id": item.revision_info.law_revision_id,
                "enforcement_date": item.revision_info.amendment_enforcement_date,
                "source_url": egov_revision_url(&item.revision_info.law_revision_id),
                "excerpts": excerpts,
            })
        })
        .collect();
    Ok(json!({
        "keyword": keyword,
        "as_of": date,
        "total_count": page.total_count,
        "next_offset": page.next_offset,
        "results": results,
    }))
}

pub fn build_law_lookup_query(
    law_title: Option<&str>,
    law_num: Option<&str>,
) -> Result<String, String> {
    let mut params = Vec::new();
    if let Some(t) = law_title.map(str::trim).filter(|s| !s.is_empty()) {
        params.push(format!("law_title={}", percent_encode_component(t)));
    }
    if let Some(n) = law_num.map(str::trim).filter(|s| !s.is_empty()) {
        params.push(format!("law_num={}", percent_encode_component(n)));
    }
    if params.is_empty() {
        return Err("law_title, law_num, または law_id のいずれかを指定してください。".to_string());
    }
    params.push("limit=5".to_string());
    Ok(params.join("&"))
}

pub fn parse_first_law_id(raw: &[u8]) -> Result<String, String> {
    let body: Value = serde_json::from_slice(raw)
        .map_err(|e| format!("e-Gov API 応答の JSON 解析に失敗しました: {e}"))?;
    let first = body
        .get("laws")
        .and_then(|v| v.as_array())
        .and_then(|arr| arr.first())
        .ok_or_else(|| "該当する法令が見つかりませんでした。".to_string())?;
    let id = first
        .pointer("/law_info/law_id")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "law_id が取得できませんでした。".to_string())?;
    Ok(id.to_string())
}

pub fn parse_egov_law_data(raw: &[u8], requested_id: &str) -> Result<EgovLaw, String> {
    let body: Value = serde_json::from_slice(raw)
        .map_err(|e| format!("e-Gov API 応答の JSON 解析に失敗しました: {e}"))?;
    let field = |path: &str| {
        body.pointer(path)
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| format!("e-Gov API 応答に {path} がありません。"))
    };
    let law_id = field("/law_info/law_id")?.to_string();
    let revision = field("/revision_info/law_revision_id")?.to_string();
    if requested_id.contains('_') && revision != requested_id {
        return Err("取得した法令履歴IDが要求した版と一致しません。".into());
    }
    let title = field("/revision_info/law_title")?.to_string();
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(field("/law_full_text")?)
        .map_err(|_| "e-Gov API の法令本文を Base64 から復号できませんでした。".to_string())?;
    let xml = String::from_utf8(bytes)
        .map_err(|_| "e-Gov API の法令本文が有効な UTF-8 ではありません。".to_string())?;
    let source_url = egov_revision_url(&revision);
    Ok(EgovLaw {
        law_id,
        title,
        revision,
        source_url,
        xml,
    })
}

pub fn search_egov_law_with(
    transport: &dyn SyncHttpTransport,
    query: &SearchEgovLawQuery,
) -> Result<Value, String> {
    let (keyword, date, limit, offset) = validate_search_args(query)?;
    let url = format!(
        "{EGOV_API}/keyword?keyword={}&asof={date}&limit={limit}&offset={offset}&response_format=json",
        percent_encode_component(&keyword)
    );
    let mut req = HttpRequest::get(&url);
    req.timeout_secs = 15;
    req.max_response_bytes = 1024 * 1024;
    let resp = transport.send(&req)?;
    if !(200..300).contains(&resp.status) {
        return Err(format!("e-Gov 法令検索に失敗しました (HTTP {})。", resp.status));
    }
    parse_egov_search(&resp.body, &date, &keyword)
}

pub fn fetch_egov_law_xml_with(
    transport: &dyn SyncHttpTransport,
    law_title: Option<&str>,
    law_num: Option<&str>,
    law_id: Option<&str>,
) -> Result<EgovLaw, String> {
    let mut resolved_id = law_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    if resolved_id.is_none() {
        let query = build_law_lookup_query(law_title, law_num)?;
        let search_url = format!("{EGOV_API}/laws?{query}");
        let mut req = HttpRequest::get(&search_url);
        req.timeout_secs = 15;
        req.max_response_bytes = 1024 * 1024;
        let resp = transport.send(&req)?;
        if !(200..300).contains(&resp.status) {
            return Err(format!("e-Gov 法令検索に失敗しました (HTTP {})。", resp.status));
        }
        resolved_id = Some(parse_first_law_id(&resp.body)?);
    }
    let id = resolved_id.unwrap();
    let data_url = format!(
        "{EGOV_API}/law_data/{}?response_format=json&law_full_text_format=xml",
        percent_encode_component(&id)
    );
    let mut req = HttpRequest::get(&data_url);
    req.timeout_secs = 20;
    req.max_response_bytes = 4 * 1024 * 1024;
    let resp = transport.send(&req)?;
    if !(200..300).contains(&resp.status) {
        return Err(format!(
            "e-Gov 法令データ取得に失敗しました (HTTP {})。",
            resp.status
        ));
    }
    parse_egov_law_data(&resp.body, &id)
}

#[cfg(target_family = "wasm")]
async fn wasm_fetch_egov_subpath(subpath_and_query: &str, max_bytes: usize) -> Result<Vec<u8>, String> {
    let proxy_url = format!("{EGOV_WEB_PROXY}/{subpath_and_query}");
    match sorane_http::wasm_fetch_bytes(&proxy_url, max_bytes).await {
        Ok(resp) if (200..300).contains(&resp.status) => return Ok(resp.body),
        Ok(resp) if resp.status == 404 => {}
        Ok(resp) => {
            return Err(format!(
                "e-Gov API 呼び出しに失敗しました (HTTP {})。",
                resp.status
            ));
        }
        Err(_) => {}
    }
    let direct_url = format!("{EGOV_API}/{subpath_and_query}");
    let resp = sorane_http::wasm_fetch_bytes(&direct_url, max_bytes).await?;
    if !(200..300).contains(&resp.status) {
        return Err(format!(
            "e-Gov API 呼び出しに失敗しました (HTTP {})。",
            resp.status
        ));
    }
    Ok(resp.body)
}

#[cfg(target_family = "wasm")]
pub async fn search_egov_law_async(query: &SearchEgovLawQuery) -> Result<Value, String> {
    let (keyword, date, limit, offset) = validate_search_args(query)?;
    let subpath = format!(
        "keyword?keyword={}&asof={date}&limit={limit}&offset={offset}&response_format=json",
        percent_encode_component(&keyword)
    );
    let raw = wasm_fetch_egov_subpath(&subpath, 1024 * 1024).await?;
    parse_egov_search(&raw, &date, &keyword)
}

#[cfg(target_family = "wasm")]
pub async fn fetch_egov_law_xml_async(
    law_title: Option<&str>,
    law_num: Option<&str>,
    law_id: Option<&str>,
) -> Result<EgovLaw, String> {
    let mut resolved_id = law_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    if resolved_id.is_none() {
        let query = build_law_lookup_query(law_title, law_num)?;
        let raw = wasm_fetch_egov_subpath(&format!("laws?{query}"), 1024 * 1024).await?;
        resolved_id = Some(parse_first_law_id(&raw)?);
    }
    let id = resolved_id.unwrap();
    let subpath = format!(
        "law_data/{}?response_format=json&law_full_text_format=xml",
        percent_encode_component(&id)
    );
    let raw = wasm_fetch_egov_subpath(&subpath, 4 * 1024 * 1024).await?;
    parse_egov_law_data(&raw, &id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sorane_http::HttpResponse;
    use std::cell::RefCell;

    struct MockTransport {
        urls: RefCell<Vec<String>>,
        responses: Vec<HttpResponse>,
    }

    impl MockTransport {
        fn new(responses: Vec<HttpResponse>) -> Self {
            Self {
                urls: RefCell::new(Vec::new()),
                responses,
            }
        }
    }

    impl SyncHttpTransport for MockTransport {
        fn send(&self, req: &HttpRequest<'_>) -> Result<HttpResponse, String> {
            let idx = self.urls.borrow().len();
            self.urls.borrow_mut().push(req.url.to_string());
            self.responses
                .get(idx)
                .cloned()
                .ok_or_else(|| "unexpected HTTP request".to_string())
        }
    }

    #[test]
    fn egov_search_and_fetch_work_with_mock_transport() {
        let search_json = r#"{
            "total_count": 1764,
            "next_offset": 3,
            "items": [{
                "law_info": {"law_id": "138AC0000000054", "law_num": "明治三十八年法律第五十四号"},
                "revision_info": {
                    "law_title": "工場抵当法",
                    "law_revision_id": "138AC0000000054_20220617_504AC0000000068",
                    "amendment_enforcement_date": "2022-06-17"
                },
                "sentences": [{"position": "mainprovision", "text": "原簿ニシテ<span>磁気ディスク</span>ヲ以"}]
            }]
        }"#.as_bytes();
        let xml_b64 = base64::engine::general_purpose::STANDARD.encode("<Law/>");
        let law_json = format!(
            r#"{{
                "law_info": {{"law_id": "138AC0000000054"}},
                "revision_info": {{
                    "law_revision_id": "138AC0000000054_20220617_504AC0000000068",
                    "law_title": "工場抵当法"
                }},
                "law_full_text": "{xml_b64}"
            }}"#
        );

        let mock = MockTransport::new(vec![
            HttpResponse {
                status: 200,
                body: search_json.to_vec(),
            },
            HttpResponse {
                status: 200,
                body: law_json.into_bytes(),
            },
        ]);

        let page = search_egov_law_with(
            &mock,
            &SearchEgovLawQuery {
                keyword: "磁気ディスク".into(),
                as_of: "2023-03-06".into(),
                limit: Some(3),
                offset: None,
            },
        )
        .unwrap();
        assert_eq!(page["results"][0]["law_title"], "工場抵当法");
        assert_eq!(page["results"][0]["excerpts"][0]["excerpt"], "原簿ニシテ磁気ディスクヲ以");

        let law = fetch_egov_law_xml_with(
            &mock,
            None,
            None,
            Some("138AC0000000054_20220617_504AC0000000068"),
        )
        .unwrap();
        assert_eq!(law.title, "工場抵当法");
        assert_eq!(law.xml, "<Law/>");
        assert_eq!(mock.urls.borrow().len(), 2);
        assert!(valid_egov_date("2024-02-29"));
        assert!(!valid_egov_date("2023-02-29"));
    }
}
