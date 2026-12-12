// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Outbound AI Content DLP preflight & local loopback LLM exemption for `ibis-office-shell`.

use std::collections::BTreeSet;

use ibis_formats::content_dlp::{is_local_llm_endpoint, mask_content_dlp, scan_content_dlp};

use crate::editor::BaseEditor;

pub(crate) const CONTENT_DLP_MODE_KEY: &str = "app.ai.content-dlp-mode";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum ContentDlpMode {
    /// Block Critical secrets (PEM private keys / Cloud API keys) and mask High/Medium PII/JWTs.
    #[default]
    BlockSecretsAndMaskPii,
    /// Block Critical secrets only; do not rewrite non-critical PII.
    BlockSecretsOnly,
    /// Disable outbound content scanning and masking.
    Off,
}

impl ContentDlpMode {
    pub(crate) fn parse(raw: Option<&str>) -> Self {
        match raw.map(str::trim).unwrap_or("").to_ascii_lowercase().as_str() {
            "block_secrets" | "block-secrets" | "secrets_only" => Self::BlockSecretsOnly,
            "off" | "disabled" | "none" => Self::Off,
            _ => Self::BlockSecretsAndMaskPii,
        }
    }
}

pub(crate) fn content_dlp_mode() -> ContentDlpMode {
    let raw = crate::settings::get(CONTENT_DLP_MODE_KEY);
    ContentDlpMode::parse(raw.as_deref())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum OutboundDlpOutcome {
    Allowed {
        text: String,
        masked_count: usize,
        categories: Vec<String>,
    },
    Blocked {
        reason: String,
        categories: Vec<String>,
    },
}

/// Apply outbound content DLP rules before sending text to an AI provider.
///
/// Local loopback LLM endpoints (`localhost`, `127.0.0.0/8`, `::1`, OnDevice) are exempt.
pub(crate) fn apply_outbound_ai_content_dlp(
    text: &str,
    is_local_llm: bool,
    mode: ContentDlpMode,
) -> OutboundDlpOutcome {
    if is_local_llm || mode == ContentDlpMode::Off || text.is_empty() {
        return OutboundDlpOutcome::Allowed {
            text: text.to_string(),
            masked_count: 0,
            categories: Vec::new(),
        };
    }

    let report = scan_content_dlp(text);
    if report.findings.is_empty() {
        return OutboundDlpOutcome::Allowed {
            text: text.to_string(),
            masked_count: 0,
            categories: Vec::new(),
        };
    }

    if report.has_critical {
        let cats: Vec<String> = report
            .findings
            .iter()
            .filter(|f| f.severity == ibis_formats::content_dlp::ContentDlpSeverity::Critical)
            .map(|f| f.category.as_str().to_string())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let cats_joined = cats.join(", ");
        let reason = crate::i18n::format(
            "shell.ai.dlp.content-blocked",
            &[("categories", &cats_joined)],
        );
        return OutboundDlpOutcome::Blocked {
            reason,
            categories: cats,
        };
    }

    if mode == ContentDlpMode::BlockSecretsAndMaskPii {
        let masked = mask_content_dlp(text);
        let cats: Vec<String> = masked
            .report
            .counts_by_category
            .keys()
            .cloned()
            .collect();
        return OutboundDlpOutcome::Allowed {
            text: masked.masked_text,
            masked_count: masked.masked_count,
            categories: cats,
        };
    }

    OutboundDlpOutcome::Allowed {
        text: text.to_string(),
        masked_count: 0,
        categories: Vec::new(),
    }
}

/// Sanitize document/tool output before returning it into an external AI conversation loop.
/// Even Critical secrets discovered in read tool results are redacted cleanly to `[REDACTED:...]`
/// rather than crashing an active conversation or leaking raw secret material.
pub(crate) fn mask_tool_result_for_ai(
    text: &str,
    is_local_llm: bool,
    mode: ContentDlpMode,
) -> (String, usize) {
    if is_local_llm || mode == ContentDlpMode::Off || text.is_empty() {
        return (text.to_string(), 0);
    }
    let masked = mask_content_dlp(text);
    (masked.masked_text, masked.masked_count)
}

pub(crate) fn ai_target_is_local_llm(target: &crate::ai::chat::Target) -> bool {
    if target.host.is_some() {
        return false;
    }
    is_local_llm_endpoint(&target.base_url)
}

#[cfg(not(target_family = "wasm"))]
pub(crate) fn native_connection_is_local_llm(conn: &crate::ai_client::NativeConnection) -> bool {
    conn.endpoint().is_some_and(is_local_llm_endpoint)
}

impl BaseEditor {
    pub(crate) fn ai_dlp_block_message_for_local(&self, is_local_llm: bool) -> Option<String> {
        if is_local_llm {
            None
        } else {
            self.ai_dlp_block_message()
        }
    }

    pub(crate) fn ai_assistant_is_local_llm(&self) -> bool {
        #[cfg(target_family = "wasm")]
        {
            let provider = crate::ai_client::BrowserProvider::load();
            matches!(
                provider,
                crate::ai_client::BrowserProvider::OpenAi
                    | crate::ai_client::BrowserProvider::Gemini
                    | crate::ai_client::BrowserProvider::Anthropic
            ) && is_local_llm_endpoint(&crate::ai_client::AiConfig::load().base_url)
        }
        #[cfg(not(target_family = "wasm"))]
        {
            let Some(panel) = &self.ai_assistant else {
                return false;
            };
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            if panel.selected_agent.is_some() {
                return false;
            }
            #[cfg(target_os = "android")]
            if panel.connection_choice == crate::ai_client::ConnectionChoice::OnDevice {
                return true;
            }
            if let Some(conn) = &panel.connection {
                return native_connection_is_local_llm(conn);
            }
            panel
                .connection_choice
                .load()
                .ok()
                .as_ref()
                .is_some_and(native_connection_is_local_llm)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn external_ai_blocks_critical_secrets_and_masks_pii() {
        let key = format!("AKIA{}", "1234567890ABCDEF");
        let blocked = apply_outbound_ai_content_dlp(
            &format!("Check key {key}"),
            false,
            ContentDlpMode::BlockSecretsAndMaskPii,
        );
        match blocked {
            OutboundDlpOutcome::Blocked { categories, .. } => {
                assert!(categories.contains(&"cloud_api_key".to_string()));
            }
            other => panic!("expected Blocked, got {other:?}"),
        }

        let allowed = apply_outbound_ai_content_dlp(
            "メール hanako@example.go.jp / 123456789018",
            false,
            ContentDlpMode::BlockSecretsAndMaskPii,
        );
        match allowed {
            OutboundDlpOutcome::Allowed {
                text,
                masked_count,
                categories,
            } => {
                assert_eq!(masked_count, 2);
                assert!(!text.contains("hanako@example.go.jp"));
                assert!(!text.contains("123456789018"));
                assert!(text.contains("[REDACTED:EMAIL]"));
                assert!(text.contains("[REDACTED:MY_NUMBER]"));
                assert_eq!(categories.len(), 2);
            }
            other => panic!("expected Allowed, got {other:?}"),
        }
    }

    #[test]
    fn local_llm_bypasses_blocking_and_masking_and_modes_work() {
        let pem = format!(
            "-----BEGIN PRIVATE KEY-----\n{}\n-----END PRIVATE KEY-----",
            "MIIBVQIBADANBgkqhkiG"
        );
        let local = apply_outbound_ai_content_dlp(
            &format!("{pem}\ntaro@example.com"),
            true,
            ContentDlpMode::BlockSecretsAndMaskPii,
        );
        match local {
            OutboundDlpOutcome::Allowed {
                text,
                masked_count,
                ..
            } => {
                assert_eq!(masked_count, 0);
                assert!(text.contains("taro@example.com"));
                assert!(text.contains("BEGIN PRIVATE KEY"));
            }
            other => panic!("expected local LLM bypass, got {other:?}"),
        }

        let secrets_only = apply_outbound_ai_content_dlp(
            "contact taro@example.com",
            false,
            ContentDlpMode::BlockSecretsOnly,
        );
        match secrets_only {
            OutboundDlpOutcome::Allowed {
                text,
                masked_count,
                ..
            } => {
                assert_eq!(masked_count, 0);
                assert!(text.contains("taro@example.com"));
            }
            other => panic!("expected unmasked email in BlockSecretsOnly, got {other:?}"),
        }

        let key = format!("sk-proj-{}1234567890", "AbCdEfGhIjKlMnOpQr");
        let off = apply_outbound_ai_content_dlp(&key, false, ContentDlpMode::Off);
        match off {
            OutboundDlpOutcome::Allowed {
                text,
                masked_count,
                ..
            } => {
                assert_eq!(masked_count, 0);
                assert_eq!(text, key);
            }
            other => panic!("expected unblocked in Off, got {other:?}"),
        }
    }

    #[test]
    fn mask_tool_result_and_target_locality_classification() {
        let token = format!("ghp_{}", "0123456789abcdef0123456789abcdef0123");
        let (masked, count) = mask_tool_result_for_ai(
            &format!("token={token} mail=a@b.jp"),
            false,
            ContentDlpMode::BlockSecretsAndMaskPii,
        );
        assert!(count >= 2);
        assert!(!masked.contains(&token));
        assert!(!masked.contains("a@b.jp"));

        let local_target = crate::ai::chat::Target {
            service: crate::ai::connection::Service::Compat,
            base_url: "http://127.0.0.1:11434/v1".to_string(),
            model: "qwen2.5".to_string(),
            key: String::new(),
            tools: Vec::new(),
            guide: String::new(),
            web_search: false,
            region: String::new(),
            aws_profile: String::new(),
            openai: Default::default(),
            host: None,
        };
        assert!(ai_target_is_local_llm(&local_target));

        let host_proxy_target = crate::ai::chat::Target {
            base_url: "http://127.0.0.1:11434/v1".to_string(),
            host: Some(Default::default()),
            ..local_target.clone()
        };
        assert!(!ai_target_is_local_llm(&host_proxy_target));

        let cloud_target = crate::ai::chat::Target {
            base_url: "https://api.openai.com/v1".to_string(),
            host: None,
            ..local_target
        };
        assert!(!ai_target_is_local_llm(&cloud_target));
    }
}
