// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Standalone offline C2PA Content Credentials verification module compiled to its own
//! on-demand WebAssembly Web Worker (`www/pkg/c2pa/ibis_c2pa_web_bg.wasm`) so `c2pa` and
//! its certificate/COSE verification stack add +0 bytes to the main `ibis_office_app.wasm`.

use std::io::Cursor;

use c2pa::settings::{TrustAnchor, TrustListKind};
use c2pa::{Context as C2paContext, Error, Reader, Settings, ValidationState};
use serde::{Deserialize, Serialize};

const MAX_ITEMS: usize = 8;
const MAX_SINGLE_ASSET_BYTES: usize = 32 * 1024 * 1024;

const MANIFEST_TRUST: &str =
    include_str!("../../ibis-office-shell/data/c2pa/C2PA-TRUST-LIST.pem");
const TSA_TRUST: &str =
    include_str!("../../ibis-office-shell/data/c2pa/C2PA-TSA-TRUST-LIST.pem");

/// Offline C2PA validation status serialized across the Web Worker boundary.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum C2paStatus {
    Trusted,
    ValidUntrusted,
    HashMismatch,
    Invalid,
    RemoteOnly,
    Malformed,
    Absent,
    Unsupported,
}

/// Sanitized C2PA provenance summary returned by [`c2pa_inspect_asset`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct C2paInspectResult {
    pub status: C2paStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issuer: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<String>,
    /// Ingredient titles (`None` when an ingredient omits its title so the UI
    /// shell can substitute the active locale's `"view.provenance-untitled"`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ingredients: Vec<Option<String>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub digital_source_types: Vec<String>,
    #[serde(default)]
    pub ai_generated_hint: bool,
}

impl C2paInspectResult {
    fn status_only(status: C2paStatus) -> Self {
        Self {
            status,
            signer: None,
            issuer: None,
            actions: Vec::new(),
            ingredients: Vec::new(),
            digital_source_types: Vec::new(),
            ai_generated_hint: false,
        }
    }
}

fn clean_caption(value: &str) -> String {
    let mut chars = value.chars().filter(|ch| {
        !ch.is_control() && !matches!(ch, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
    });
    let mut out: String = chars.by_ref().take(48).collect();
    if chars.next().is_some() {
        out.push('…');
    }
    out
}

fn is_ai_digital_source_type(uri: &str) -> bool {
    let lower = uri.to_ascii_lowercase().replace('_', "");
    lower.contains("algorithmicmedia")
        || lower.contains("trainedalgorithmicmedia")
        || lower.contains("compositesynthetic")
        || lower.contains("algorithmicenhanced")
}

fn offline_settings(custom_trust_anchors_pem: Option<&str>) -> Settings {
    let mut settings = Settings::new();
    settings.verify.verify_after_reading = true;
    settings.verify.ocsp_fetch = false;
    settings.verify.remote_manifest_fetch = false;
    // Enforce zero outbound network hosts inside the offline C2PA worker.
    settings.core.allowed_network_hosts = Some(Vec::new());
    settings.trust.anchors = Some(if let Some(pem) = custom_trust_anchors_pem {
        vec![TrustAnchor {
            trust_anchors: pem.into(),
            trust_uri: Some("urn:sorane-docs:custom-trust-anchor".into()),
            ..TrustAnchor::default()
        }]
    } else {
        vec![
            TrustAnchor {
                trust_anchors: MANIFEST_TRUST.into(),
                trust_uri: Some("https://c2pa.org/trustlist".into()),
                ..TrustAnchor::default()
            },
            TrustAnchor {
                trust_anchors: TSA_TRUST.into(),
                trust_uri: Some(
                    "https://github.com/c2pa-org/conformance-public/blob/92de7d8c2510160fa816d2ae90957e52a9ea62d4/trust-list/C2PA-TSA-TRUST-LIST.pem"
                        .into(),
                ),
                trust_kind: TrustListKind::TSA,
                ..TrustAnchor::default()
            },
        ]
    });
    settings
}

pub fn inspect_with_trust(
    mime_type: &str,
    bytes: &[u8],
    custom_trust_anchors_pem: Option<&str>,
) -> C2paInspectResult {
    if bytes.is_empty() || bytes.len() > MAX_SINGLE_ASSET_BYTES {
        return C2paInspectResult::status_only(C2paStatus::Unsupported);
    }

    let reader = match C2paContext::new()
        .with_settings(offline_settings(custom_trust_anchors_pem))
        .and_then(|ctx| Reader::from_context(ctx).with_stream(mime_type, Cursor::new(bytes)))
    {
        Ok(r) => r,
        Err(Error::JumbfNotFound) => return C2paInspectResult::status_only(C2paStatus::Absent),
        Err(Error::RemoteManifestUrl(_) | Error::RemoteManifestFetch(_)) => {
            return C2paInspectResult::status_only(C2paStatus::RemoteOnly);
        }
        Err(Error::UnsupportedType) => {
            return C2paInspectResult::status_only(C2paStatus::Unsupported);
        }
        Err(_) => return C2paInspectResult::status_only(C2paStatus::Malformed),
    };

    let status = match reader.validation_state() {
        ValidationState::Trusted => C2paStatus::Trusted,
        ValidationState::Valid => C2paStatus::ValidUntrusted,
        ValidationState::Invalid => {
            let hash_mismatch = reader
                .validation_results()
                .and_then(|results| results.active_manifest())
                .is_some_and(|active| {
                    active.failure().iter().any(|s| {
                        matches!(
                            s.code(),
                            "assertion.dataHash.mismatch" | "assertion.boxesHash.mismatch"
                        )
                    })
                });
            return C2paInspectResult::status_only(if hash_mismatch {
                C2paStatus::HashMismatch
            } else {
                C2paStatus::Invalid
            });
        }
    };

    let Some(manifest) = reader.active_manifest() else {
        return C2paInspectResult::status_only(C2paStatus::Malformed);
    };
    let signature = manifest.signature_info();
    let mut actions = Vec::new();
    let mut digital_source_types = Vec::new();
    let mut ai_generated_hint = false;

    for assertion in manifest
        .assertions()
        .iter()
        .filter(|item| matches!(item.label(), "c2pa.actions" | "c2pa.actions.v2"))
    {
        if let Ok(record) = assertion.to_assertion::<c2pa::assertions::Actions>() {
            for action in record.actions() {
                if actions.len() < MAX_ITEMS {
                    actions.push(clean_caption(action.action()));
                }
                if let Some(dst) = action.source_type() {
                    let dst_str = serde_json::to_value(dst)
                        .ok()
                        .and_then(|v| v.as_str().map(str::to_string))
                        .unwrap_or_else(|| format!("{dst:?}"));
                    if is_ai_digital_source_type(&dst_str) {
                        ai_generated_hint = true;
                    }
                    if digital_source_types.len() < MAX_ITEMS {
                        let cleaned: String = dst_str
                            .chars()
                            .filter(|ch| {
                                !ch.is_control()
                                    && !matches!(
                                        ch,
                                        '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
                                    )
                            })
                            .take(128)
                            .collect();
                        if !digital_source_types.contains(&cleaned) {
                            digital_source_types.push(cleaned);
                        }
                    }
                }
            }
        }
    }

    let ingredients = manifest
        .ingredients()
        .iter()
        .take(MAX_ITEMS)
        .map(|ing| ing.title().map(clean_caption))
        .collect();

    C2paInspectResult {
        status,
        signer: signature
            .and_then(|info| info.common_name.as_deref())
            .map(clean_caption),
        issuer: signature
            .and_then(|info| info.issuer.as_deref())
            .map(clean_caption),
        actions,
        ingredients,
        digital_source_types,
        ai_generated_hint,
    }
}

/// Inspect an image asset (`image/jpeg`, `image/png`, `image/tiff`, `image/webp`) offline
/// against the embedded C2PA and TSA trust lists and return JSON-serialized [`C2paInspectResult`].
#[cfg_attr(target_family = "wasm", wasm_bindgen::prelude::wasm_bindgen)]
pub fn c2pa_inspect_asset(mime_type: &str, bytes: &[u8]) -> Result<String, String> {
    let report = inspect_with_trust(mime_type, bytes, None);
    serde_json::to_string(&report).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use c2pa::{Builder, SigningAlg};
    use image::{DynamicImage, ImageFormat, Rgb, RgbImage, Rgba, RgbaImage};

    const ROOT: &str = include_str!("../../ibis-office-shell/tests/fixtures/c2pa/root.pem");
    const SIGNER: &[u8] =
        include_bytes!("../../ibis-office-shell/tests/fixtures/c2pa/signer.pem");
    const KEY: &[u8] =
        include_bytes!("../../ibis-office-shell/tests/fixtures/c2pa/signer-key.pem");
    const COMMENT: &[u8] = b"synthetic C2PA worker hash binding test";

    fn synthetic_bytes(format: ImageFormat) -> Vec<u8> {
        let img = if format == ImageFormat::Jpeg {
            DynamicImage::ImageRgb8(RgbImage::from_fn(16, 16, |x, y| {
                Rgb([(x * 16) as u8, (y * 16) as u8, 127])
            }))
        } else {
            DynamicImage::ImageRgba8(RgbaImage::from_fn(16, 16, |x, y| {
                Rgba([(x * 16) as u8, (y * 16) as u8, 127, 255])
            }))
        };
        let mut dest = Cursor::new(Vec::new());
        img.write_to(&mut dest, format).unwrap();
        let mut data = dest.into_inner();
        if format == ImageFormat::Jpeg {
            let mut comment = vec![0xff, 0xfe];
            comment.extend_from_slice(&((COMMENT.len() + 2) as u16).to_be_bytes());
            comment.extend_from_slice(COMMENT);
            data.splice(2..2, comment);
        }
        data
    }

    fn sign_asset(original: &[u8], mime: &str, remote: bool) -> Vec<u8> {
        let signer = c2pa::create_signer::from_keys(SIGNER, KEY, SigningAlg::Es256, None).unwrap();
        let ctx = C2paContext::new()
            .with_settings(offline_settings(Some(ROOT)))
            .unwrap();
        let claim_version = if remote { 1 } else { 2 };
        let mut builder = Builder::from_context(ctx)
            .with_definition(serde_json::json!({
                "title": "Synthetic worker image",
                "claim_version": claim_version
            }))
            .unwrap();
        if !remote {
            builder
                .add_action(serde_json::json!({
                    "action": "c2pa.created",
                    "digitalSourceType": "http://cv.iptc.org/newscodes/digitalsourcetype/trainedAlgorithmicMedia"
                }))
                .unwrap();
            builder.add_ingredient(
                serde_json::from_value::<c2pa::Ingredient>(serde_json::json!({
                    "title": "Synthetic source",
                    "format": "image/png",
                    "relationship": "componentOf",
                    "instance_id": "urn:uuid:00000000-0000-4000-8000-000000000001"
                }))
                .unwrap(),
            );
        } else {
            builder.set_remote_url("https://127.0.0.1:9/must-not-fetch.c2pa");
            builder.set_no_embed(true);
        }
        let mut dest = Cursor::new(Vec::new());
        builder
            .sign(signer.as_ref(), mime, &mut Cursor::new(original), &mut dest)
            .unwrap();
        dest.into_inner()
    }

    #[test]
    fn verifies_trusted_and_untrusted_jpeg_png_tiff_offline() {
        for (mime, format) in [
            ("image/jpeg", ImageFormat::Jpeg),
            ("image/png", ImageFormat::Png),
            ("image/tiff", ImageFormat::Tiff),
        ] {
            let raw = synthetic_bytes(format);
            let signed = sign_asset(&raw, mime, false);

            let trusted = inspect_with_trust(mime, &signed, Some(ROOT));
            assert_eq!(trusted.status, C2paStatus::Trusted);
            assert_eq!(trusted.signer.as_deref(), Some("Synthetic image signer"));
            assert_eq!(trusted.actions, vec!["c2pa.created"]);
            assert_eq!(
                trusted.ingredients,
                vec![Some("Synthetic source".to_string())]
            );
            assert!(trusted.ai_generated_hint);

            let json = c2pa_inspect_asset(mime, &signed).unwrap();
            let prod: C2paInspectResult = serde_json::from_str(&json).unwrap();
            assert_eq!(prod.status, C2paStatus::ValidUntrusted);
            assert_eq!(prod.signer.as_deref(), Some("Synthetic image signer"));

            let absent_json = c2pa_inspect_asset(mime, &raw).unwrap();
            let absent: C2paInspectResult = serde_json::from_str(&absent_json).unwrap();
            assert_eq!(absent.status, C2paStatus::Absent);
        }
    }

    #[test]
    fn detects_hash_mismatch_and_blocks_remote_manifest_fetch() {
        let raw = synthetic_bytes(ImageFormat::Jpeg);
        let mut tampered = sign_asset(&raw, "image/jpeg", false);
        let pos = tampered
            .windows(COMMENT.len())
            .position(|w| w == COMMENT)
            .unwrap();
        tampered[pos] ^= 1;
        let mismatch = inspect_with_trust("image/jpeg", &tampered, Some(ROOT));
        assert_eq!(mismatch.status, C2paStatus::HashMismatch);
        assert!(mismatch.signer.is_none());

        let remote = sign_asset(&raw, "image/jpeg", true);
        let remote_res: C2paInspectResult =
            serde_json::from_str(&c2pa_inspect_asset("image/jpeg", &remote).unwrap()).unwrap();
        assert_eq!(remote_res.status, C2paStatus::RemoteOnly);
    }

    #[test]
    fn cleans_control_and_bidi_characters_in_captions() {
        assert_eq!(clean_caption("a\n\r\t\u{202e}b\u{2066}c"), "abc");
        assert_eq!(
            clean_caption(&"字".repeat(49)),
            format!("{}…", "字".repeat(48))
        );
    }
}
