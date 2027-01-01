// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork

//! Thin shim re-exporting [`sorane_gov::law`] (ADR-0002) and adding browser
//! WASM fetch helpers for soraneDocs.

#![forbid(unsafe_code)]

pub use sorane_gov::law::{
    EGOV_API, EgovLaw, SearchEgovLawQuery, build_law_lookup_query, egov_revision_url,
    fetch_egov_law_xml_with, parse_egov_law_data, parse_egov_search, parse_first_law_id,
    search_egov_law_with, valid_egov_date, validate_search_args,
};

#[cfg(target_family = "wasm")]
const EGOV_WEB_PROXY: &str = "/api/egov-law";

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
pub async fn search_egov_law_async(
    query: &SearchEgovLawQuery,
) -> Result<serde_json::Value, String> {
    let (keyword, date, limit, offset) = validate_search_args(query)?;
    let subpath = format!(
        "keyword?keyword={}&asof={date}&limit={limit}&offset={offset}&response_format=json",
        sorane_gov::http::percent_encode_component(&keyword)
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
    let id = resolved_id.ok_or_else(|| "法令IDを特定できませんでした。".to_string())?;
    let subpath = format!(
        "law_data/{}?response_format=json&law_full_text_format=xml",
        sorane_gov::http::percent_encode_component(&id)
    );
    let raw = wasm_fetch_egov_subpath(&subpath, 4 * 1024 * 1024).await?;
    parse_egov_law_data(&raw, &id)
}
