// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork

//! e-Gov Law API v2 client for searching historical statutes and fetching XML bodies.

use base64::Engine as _;
use serde::Deserialize;
use serde_json::Value;

const EGOV_API: &str = "https://laws.e-gov.go.jp/api/2";
#[cfg(target_family = "wasm")]
const EGOV_WEB_PROXY: &str = "/api/egov-law";

fn egov_revision_url(revision: &str) -> String {
    format!(
        "{EGOV_API}/law_data/{}?response_format=xml",
        crate::ai_client::percent_encode_component(revision)
    )
}

fn validate_search_args(
    args: &crate::ai_tools::SearchEgovLawArgs,
) -> Result<(String, String, u32, u32), String> {
    let keyword = args.keyword.trim();
    let date = args.as_of.trim();
    let limit = args.limit.unwrap_or(8);
    let offset = args.offset.unwrap_or(0);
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

#[cfg(not(target_family = "wasm"))]
pub(crate) fn search_egov_law(args: crate::ai_tools::SearchEgovLawArgs) -> Result<Value, String> {
    let (keyword, date, limit, offset) = validate_search_args(&args)?;
    let url = format!(
        "{EGOV_API}/keyword?keyword={}&asof={date}&limit={limit}&offset={offset}&response_format=json",
        crate::ai_client::percent_encode_component(&keyword)
    );
    let output = std::process::Command::new("curl")
        .args([
            "--disable",
            "--proto",
            "=https",
            "--fail",
            "--silent",
            "--max-time",
            "15",
            "--max-filesize",
            "1048576",
            "--url",
            &url,
        ])
        .output()
        .map_err(|error| format!("e-Gov 法令検索を起動できませんでした: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "e-Gov 法令検索に失敗しました ({})。",
            output.status
        ));
    }
    parse_egov_search(&output.stdout, &date, &keyword)
}

#[cfg(target_family = "wasm")]
async fn wasm_fetch_url_bytes(url: &str, max_bytes: usize) -> Result<(u16, Vec<u8>), String> {
    use wasm_bindgen::{JsCast as _, JsValue};
    use wasm_bindgen_futures::JsFuture;

    let global = js_sys::global();
    let fetch_fn = js_sys::Reflect::get(&global, &JsValue::from_str("fetch"))
        .ok()
        .and_then(|v| v.dyn_into::<js_sys::Function>().ok())
        .ok_or_else(|| "ブラウザの fetch API を利用できません。".to_string())?;
    let promise = fetch_fn
        .call1(&global, &JsValue::from_str(url))
        .map_err(|e| format!("e-Gov API 通信エラー: {e:?}"))?
        .dyn_into::<js_sys::Promise>()
        .map_err(|_| "fetch が Promise を返しませんでした。".to_string())?;
    let response = JsFuture::from(promise)
        .await
        .map_err(|e| format!("e-Gov API 通信エラー: {e:?}"))?;
    let status = js_sys::Reflect::get(&response, &JsValue::from_str("status"))
        .ok()
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0) as u16;
    if !(200..300).contains(&status) {
        return Ok((status, Vec::new()));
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
        return Err(format!("e-Gov API 応答が上限 ({max_bytes} bytes) を超えました。"));
    }
    Ok((status, text.into_bytes()))
}

#[cfg(target_family = "wasm")]
async fn wasm_fetch_egov_subpath(subpath_and_query: &str, max_bytes: usize) -> Result<Vec<u8>, String> {
    let proxy_url = format!("{EGOV_WEB_PROXY}/{subpath_and_query}");
    match wasm_fetch_url_bytes(&proxy_url, max_bytes).await {
        Ok((200..=299, bytes)) => return Ok(bytes),
        Ok((404, _)) => {}
        Ok((status, _)) => {
            return Err(format!("e-Gov API 呼び出しに失敗しました (HTTP {status})。"));
        }
        Err(_) => {}
    }
    let direct_url = format!("{EGOV_API}/{subpath_and_query}");
    let (status, bytes) = wasm_fetch_url_bytes(&direct_url, max_bytes).await?;
    if !(200..=299).contains(&status) {
        return Err(format!("e-Gov API 呼び出しに失敗しました (HTTP {status})。"));
    }
    Ok(bytes)
}

#[cfg(target_family = "wasm")]
pub(crate) async fn search_egov_law_async(
    args: crate::ai_tools::SearchEgovLawArgs,
) -> Result<Value, String> {
    let (keyword, date, limit, offset) = validate_search_args(&args)?;
    let subpath = format!(
        "keyword?keyword={}&asof={date}&limit={limit}&offset={offset}&response_format=json",
        crate::ai_client::percent_encode_component(&keyword)
    );
    let raw = wasm_fetch_egov_subpath(&subpath, 1024 * 1024).await?;
    parse_egov_search(&raw, &date, &keyword)
}

fn valid_egov_date(date: &str) -> bool {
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
    let (Ok(y), Ok(m), Ok(d)) = (year.parse::<i32>(), month.parse::<u8>(), day.parse::<u8>()) else {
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

fn parse_egov_search(raw: &[u8], date: &str, keyword: &str) -> Result<Value, String> {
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

/// A versioned statute and its decoded e-Gov XML body.
pub(crate) struct EgovLaw {
    pub law_id: String,
    pub title: String,
    pub revision: String,
    pub source_url: String,
    pub xml: String,
}

fn build_law_lookup_query(law_title: Option<&str>, law_num: Option<&str>) -> Result<String, String> {
    let mut params = Vec::new();
    if let Some(t) = law_title.map(str::trim).filter(|s| !s.is_empty()) {
        params.push(format!(
            "law_title={}",
            crate::ai_client::percent_encode_component(t)
        ));
    }
    if let Some(n) = law_num.map(str::trim).filter(|s| !s.is_empty()) {
        params.push(format!(
            "law_num={}",
            crate::ai_client::percent_encode_component(n)
        ));
    }
    if params.is_empty() {
        return Err("law_title, law_num, または law_id のいずれかを指定してください。".to_string());
    }
    params.push("limit=5".to_string());
    Ok(params.join("&"))
}

fn parse_first_law_id(raw: &[u8]) -> Result<String, String> {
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

fn parse_egov_law_data(raw: &[u8], requested_id: &str) -> Result<EgovLaw, String> {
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

#[cfg(not(target_family = "wasm"))]
pub(crate) fn fetch_egov_law_xml(
    law_title: Option<&str>,
    law_num: Option<&str>,
    law_id: Option<&str>,
) -> Result<EgovLaw, String> {
    let mut resolved_id = law_id.map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
    if resolved_id.is_none() {
        let query = build_law_lookup_query(law_title, law_num)?;
        let search_url = format!("{EGOV_API}/laws?{query}");
        let out = std::process::Command::new("curl")
            .args(["-sSL", "--fail", "--max-time", "15", &search_url])
            .output()
            .map_err(|e| format!("e-Gov API 呼び出しに失敗しました: {e}"))?;
        if !out.status.success() {
            return Err(format!("e-Gov 法令検索に失敗しました (status={})", out.status));
        }
        resolved_id = Some(parse_first_law_id(&out.stdout)?);
    }
    let id = resolved_id.unwrap();
    let data_url = format!(
        "{EGOV_API}/law_data/{}?response_format=json&law_full_text_format=xml",
        crate::ai_client::percent_encode_component(&id)
    );
    let out = std::process::Command::new("curl")
        .args(["-sSL", "--fail", "--max-time", "20", &data_url])
        .output()
        .map_err(|e| format!("e-Gov 法令データ取得に失敗しました: {e}"))?;
    if !out.status.success() {
        return Err(format!("e-Gov 法令データ取得に失敗しました (status={})", out.status));
    }
    parse_egov_law_data(&out.stdout, &id)
}

#[cfg(target_family = "wasm")]
pub(crate) async fn fetch_egov_law_xml_async(
    law_title: Option<&str>,
    law_num: Option<&str>,
    law_id: Option<&str>,
) -> Result<EgovLaw, String> {
    let mut resolved_id = law_id.map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
    if resolved_id.is_none() {
        let query = build_law_lookup_query(law_title, law_num)?;
        let raw = wasm_fetch_egov_subpath(&format!("laws?{query}"), 1024 * 1024).await?;
        resolved_id = Some(parse_first_law_id(&raw)?);
    }
    let id = resolved_id.unwrap();
    let subpath = format!(
        "law_data/{}?response_format=json&law_full_text_format=xml",
        crate::ai_client::percent_encode_component(&id)
    );
    let raw = wasm_fetch_egov_subpath(&subpath, 4 * 1024 * 1024).await?;
    parse_egov_law_data(&raw, &id)
}

#[cfg(target_family = "wasm")]
pub(crate) fn fetch_egov_law_xml(
    _law_title: Option<&str>,
    _law_num: Option<&str>,
    _law_id: Option<&str>,
) -> Result<EgovLaw, String> {
    Err("Web 版では非同期 e-Gov 取得経路を使用してください。".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn egov_search_uses_revision_metadata_and_keeps_coarse_positions() {
        let raw = r#"{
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
        }"#;
        let page = parse_egov_search(raw.as_bytes(), "2023-03-06", "磁気ディスク").unwrap();
        assert_eq!(page["as_of"], "2023-03-06");
        assert_eq!(page["next_offset"], 3);
        let item = &page["results"][0];
        assert_eq!(item["law_title"], "工場抵当法");
        assert_eq!(
            item["source_url"],
            egov_revision_url("138AC0000000054_20220617_504AC0000000068")
        );
        assert_eq!(item["excerpts"][0]["position"], "mainprovision");
        assert_eq!(item["excerpts"][0]["excerpt"], "原簿ニシテ磁気ディスクヲ以");
        assert!(valid_egov_date("2024-02-29"));
        assert!(!valid_egov_date("2023-02-29"));
        assert!(!valid_egov_date("2023-3-06"));
    }

    #[cfg(not(target_family = "wasm"))]
    #[test]
    #[ignore = "queries the public e-Gov API"]
    fn egov_live_historical_search_and_revision_fetch() {
        let args = crate::ai_tools::SearchEgovLawArgs {
            keyword: "磁気ディスク".into(),
            as_of: "2023-03-06".into(),
            limit: Some(3),
            offset: None,
        };
        let page = search_egov_law(args).unwrap();
        let item = &page["results"][0];
        let revision = item["law_revision_id"].as_str().unwrap();
        assert!(!item["law_title"].as_str().unwrap().is_empty());
        assert!(
            item["excerpts"][0]["excerpt"]
                .as_str()
                .unwrap()
                .contains("磁気ディスク")
        );
        let law = fetch_egov_law_xml(None, None, Some(revision)).unwrap();
        assert_eq!(law.revision, revision);
        assert_eq!(law.source_url, item["source_url"]);
        let doc = ibis_lawtext::parse_law_xml(&law.xml).unwrap();
        assert_eq!(doc.law_title, law.title);
    }
}
