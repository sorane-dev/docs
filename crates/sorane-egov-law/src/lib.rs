// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork

//! Thin facade delegating e-Gov Law API v2 calls to [`sorane_gov::law`]
//! over [`sorane_http::SyncHttpTransport`] or WASM fetch.

#![forbid(unsafe_code)]

pub use sorane_gov::law::{
    EGOV_API, EgovLaw, SearchEgovLawQuery, build_law_lookup_query, egov_revision_url,
    parse_egov_law_data, parse_egov_search, parse_first_law_id, valid_egov_date,
    validate_search_args,
};

use serde_json::Value;
use sorane_http::SyncHttpTransport;

#[cfg(target_family = "wasm")]
const EGOV_WEB_PROXY: &str = "/api/egov-law";

struct TransportBridge<'a, T: SyncHttpTransport + ?Sized>(&'a T);

impl<T: SyncHttpTransport + ?Sized> sorane_gov::SyncHttpTransport for TransportBridge<'_, T> {
    fn send(&self, req: &sorane_gov::HttpRequest<'_>) -> Result<sorane_gov::HttpResponse, String> {
        let bridged = sorane_http::HttpRequest {
            method: req.method,
            url: req.url,
            headers: req.headers,
            body: req.body,
            timeout_secs: req.timeout_secs,
            max_response_bytes: req.max_response_bytes,
        };
        let resp = self.0.send(&bridged)?;
        Ok(sorane_gov::HttpResponse {
            status: resp.status,
            body: resp.body,
        })
    }
}

pub fn search_egov_law_with(
    transport: &dyn SyncHttpTransport,
    query: &SearchEgovLawQuery,
) -> Result<Value, String> {
    let bridge = TransportBridge(transport);
    sorane_gov::law::search_egov_law_with(&bridge, query)
}

pub fn fetch_egov_law_xml_with(
    transport: &dyn SyncHttpTransport,
    law_title: Option<&str>,
    law_num: Option<&str>,
    law_id: Option<&str>,
) -> Result<EgovLaw, String> {
    let bridge = TransportBridge(transport);
    sorane_gov::law::fetch_egov_law_xml_with(&bridge, law_title, law_num, law_id)
}

#[cfg(target_family = "wasm")]
async fn wasm_fetch_egov_subpath(
    subpath_and_query: &str,
    max_bytes: usize,
) -> Result<Vec<u8>, String> {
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
        sorane_http::percent_encode_component(&keyword)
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
    let id = resolved_id.ok_or_else(|| "law_id が取得できませんでした。".to_string())?;
    let subpath = format!(
        "law_data/{}?response_format=json&law_full_text_format=xml",
        sorane_http::percent_encode_component(&id)
    );
    let raw = wasm_fetch_egov_subpath(&subpath, 4 * 1024 * 1024).await?;
    parse_egov_law_data(&raw, &id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sorane_http::{HttpRequest, HttpResponse};
    use std::cell::RefCell;

    struct MockTransport {
        urls: RefCell<Vec<String>>,
        responses: Vec<HttpResponse>,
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
    fn egov_law_facade_bridges_search_and_date_validation() {
        assert!(valid_egov_date("2024-02-29"));
        assert!(!valid_egov_date("2023-02-29"));

        let transport = MockTransport {
            urls: RefCell::new(Vec::new()),
            responses: vec![HttpResponse {
                status: 200,
                body: br#"{"total_count":1,"next_offset":null,"items":[{"law_info":{"law_id":"L1","law_num":"N1"},"revision_info":{"law_title":"T1","law_revision_id":"L1_R1","amendment_enforcement_date":"2024-01-01"},"sentences":[{"position":"1","text":"<span>test</span>"}]}]}"#.to_vec(),
            }],
        };
        let query = SearchEgovLawQuery {
            keyword: "test".into(),
            as_of: "2024-04-01".into(),
            limit: Some(5),
            offset: Some(0),
        };
        let val = search_egov_law_with(&transport, &query).unwrap();
        assert_eq!(val["total_count"], 1);
        assert_eq!(val["results"][0]["law_id"], "L1");
        assert!(transport.urls.borrow()[0].starts_with(EGOV_API));
    }
}
