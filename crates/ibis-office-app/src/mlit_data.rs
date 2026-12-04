// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use std::{io::Read, path::Path, time::Duration};

use ibis_formats::mlit_gis::open_api::{self, Query, Request};

const MAX_QUERY: u64 = 32 * 1024;
const MAX_RESPONSE: u64 = 32 * 1024 * 1024;

fn read_limited(reader: impl Read, limit: u64) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    reader
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    if bytes.len() as u64 > limit {
        return Err("MLIT input exceeds the byte limit; narrow the query".into());
    }
    Ok(bytes)
}

fn fetch(request: Request) -> Result<(Vec<u8>, Option<String>), String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .https_only(true)
        .http_status_as_error(false)
        .max_redirects(0)
        .timeout_global(Some(Duration::from_secs(30)))
        .build()
        .into();
    let mut http = agent.get(request.url).query_pairs(request.parameters);
    if request.uses_key {
        let key = std::env::var("REINFOLIB_API_KEY")
            .ok()
            .filter(|value| !value.trim().is_empty())
            .ok_or("Set REINFOLIB_API_KEY to the subscription key issued for this API")?;
        http = http.header("Ocp-Apim-Subscription-Key", key.trim());
    }
    let mut response = http
        .call()
        .map_err(|_| "Could not connect to the selected MLIT API")?;
    if !response.status().is_success() {
        return Err(format!(
            "MLIT API returned HTTP {}",
            response.status().as_u16()
        ));
    }
    let date = response
        .headers()
        .get("Date")
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    let body = read_limited(response.body_mut().as_reader(), MAX_RESPONSE)?;
    Ok((body, date))
}

pub fn export(query: &Path, saved_response: Option<&Path>) -> Result<Vec<u8>, String> {
    let file =
        std::fs::File::open(query).map_err(|error| format!("{}: {error}", query.display()))?;
    let query: Query = serde_json::from_slice(&read_limited(file, MAX_QUERY)?)
        .map_err(|e| format!("Invalid MLIT query: {e}"))?;
    let request = query.request().map_err(|error| error.to_string())?;
    let (response, date) = if let Some(path) = saved_response {
        let file =
            std::fs::File::open(path).map_err(|error| format!("{}: {error}", path.display()))?;
        (read_limited(file, MAX_RESPONSE)?, None)
    } else {
        fetch(request)?
    };
    open_api::xlsx(&query, &response, date.as_deref()).map_err(|error| error.to_string())
}
