// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork

//! Thin `ibis-office-shell` adapter delegating e-Gov Law API v2 calls to
//! [`sorane_egov_law`] over [`sorane_http::UreqTransport`] (desktop) or
//! `sorane_egov_law`'s WASM fetch path.

use serde_json::Value;

pub(crate) use sorane_egov_law::EgovLaw;

fn to_query(args: &crate::ai_tools::SearchEgovLawArgs) -> sorane_egov_law::SearchEgovLawQuery {
    sorane_egov_law::SearchEgovLawQuery {
        keyword: args.keyword.clone(),
        as_of: args.as_of.clone(),
        limit: args.limit,
        offset: args.offset,
    }
}

#[cfg(not(target_family = "wasm"))]
pub(crate) fn search_egov_law(args: crate::ai_tools::SearchEgovLawArgs) -> Result<Value, String> {
    sorane_egov_law::search_egov_law_with(&sorane_http::UreqTransport, &to_query(&args))
}

#[cfg(target_family = "wasm")]
pub(crate) async fn search_egov_law_async(
    args: crate::ai_tools::SearchEgovLawArgs,
) -> Result<Value, String> {
    sorane_egov_law::search_egov_law_async(&to_query(&args)).await
}

#[cfg(not(target_family = "wasm"))]
pub(crate) fn fetch_egov_law_xml(
    law_title: Option<&str>,
    law_num: Option<&str>,
    law_id: Option<&str>,
) -> Result<EgovLaw, String> {
    sorane_egov_law::fetch_egov_law_xml_with(
        &sorane_http::UreqTransport,
        law_title,
        law_num,
        law_id,
    )
}

#[cfg(target_family = "wasm")]
pub(crate) async fn fetch_egov_law_xml_async(
    law_title: Option<&str>,
    law_num: Option<&str>,
    law_id: Option<&str>,
) -> Result<EgovLaw, String> {
    sorane_egov_law::fetch_egov_law_xml_async(law_title, law_num, law_id).await
}

#[cfg(target_family = "wasm")]
pub(crate) fn fetch_egov_law_xml(
    _law_title: Option<&str>,
    _law_num: Option<&str>,
    _law_id: Option<&str>,
) -> Result<EgovLaw, String> {
    Err("Web 版では非同期 e-Gov 取得経路を使用してください。".into())
}
