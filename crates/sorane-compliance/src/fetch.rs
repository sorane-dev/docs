// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Bounded HTTPS fetcher for FedRAMP CR26 manifests, profiles, and schemas.

use sorane_http::{HttpRequest, SyncHttpTransport};

use crate::core::RuleSetSnapshot;
use crate::error::ComplianceError;
use crate::fedramp_cr26::{Cr26ImportRequest, Cr26Manifest, import_cr26_profile};

/// Official latest CR26 manifest URL published by FedRAMP.
pub const DEFAULT_CR26_MANIFEST_URL: &str =
    "https://www.fedramp.gov/2026/sources/latest/manifest.json";

/// Upper bound on any single fetched CR26 JSON document (8 MiB).
pub const MAX_CR26_ASSET_BYTES: usize = 8 * 1024 * 1024;

/// Raw downloaded artifacts paired with their verified [`RuleSetSnapshot`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FetchedCr26Bundle {
    pub snapshot: RuleSetSnapshot,
    pub manifest_bytes: Vec<u8>,
    pub profile_bytes: Vec<u8>,
    pub schema_bytes: Vec<u8>,
}

fn fetch_https_bytes(
    transport: &dyn SyncHttpTransport,
    url: &str,
    label: &str,
) -> Result<Vec<u8>, ComplianceError> {
    if !url.starts_with("https://") {
        return Err(ComplianceError::Http(format!(
            "refusing non-HTTPS URL for {label}: {url}"
        )));
    }
    let mut req = HttpRequest::get(url);
    req.max_response_bytes = MAX_CR26_ASSET_BYTES;
    req.headers = &[("Accept", "application/json")];
    let resp = transport
        .send(&req)
        .map_err(|e| ComplianceError::Http(format!("failed to fetch {label} ({url}): {e}")))?;
    if resp.status != 200 {
        return Err(ComplianceError::Http(format!(
            "unexpected HTTP status {} fetching {label} ({url})",
            resp.status
        )));
    }
    Ok(resp.body)
}

/// Fetch a CR26 manifest, selected profile JSON, and rules schema using `transport`,
/// enforcing HTTPS, manifest SHA-256 verification, and CR26 JSON Schema validation.
pub fn fetch_cr26_profile_with_transport(
    transport: &dyn SyncHttpTransport,
    manifest_url: &str,
    profile_key: &str,
    use_minified: bool,
    expected_schema_sha256: Option<&str>,
    fetched_at: &str,
) -> Result<FetchedCr26Bundle, ComplianceError> {
    let manifest_bytes = fetch_https_bytes(transport, manifest_url, "CR26 manifest")?;
    let manifest: Cr26Manifest = serde_json::from_slice(&manifest_bytes)?;
    let pair = manifest
        .profiles
        .get(profile_key)
        .ok_or_else(|| ComplianceError::ProfileNotFound {
            profile: profile_key.to_string(),
        })?;
    let asset = if use_minified {
        &pair.minified
    } else {
        &pair.formatted
    };

    let profile_bytes = fetch_https_bytes(transport, &asset.url, &format!("profile '{profile_key}'"))?;
    let schema_bytes = fetch_https_bytes(transport, &manifest.schema_url, "CR26 rules schema")?;

    let snapshot = import_cr26_profile(&Cr26ImportRequest {
        manifest_bytes: &manifest_bytes,
        manifest_url,
        profile_key,
        profile_bytes: &profile_bytes,
        use_minified,
        schema_bytes: &schema_bytes,
        expected_schema_sha256,
        fetched_at,
    })?;

    Ok(FetchedCr26Bundle {
        snapshot,
        manifest_bytes,
        profile_bytes,
        schema_bytes,
    })
}

/// Fetch and verify a CR26 profile over live HTTPS using [`sorane_http::UreqTransport`].
#[cfg(not(target_family = "wasm"))]
pub fn fetch_cr26_profile_online(
    manifest_url: &str,
    profile_key: &str,
    use_minified: bool,
    expected_schema_sha256: Option<&str>,
    fetched_at: &str,
) -> Result<FetchedCr26Bundle, ComplianceError> {
    fetch_cr26_profile_with_transport(
        &sorane_http::UreqTransport,
        manifest_url,
        profile_key,
        use_minified,
        expected_schema_sha256,
        fetched_at,
    )
}
