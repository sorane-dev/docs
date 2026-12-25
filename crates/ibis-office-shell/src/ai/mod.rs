// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! AIアシスタント (#229, #231). This stage: the connections (設定 > AI), the keys' keeping, the test connection and the send log.
//! The panel, the sending and the tools come in the next stages. Not in the browser build: it has neither `curl` nor an operating
//! system's vault (the host's storage service is the later stage for the web).

pub mod connection;
pub mod key_seal;
pub mod models;
/// Whether this build has the AIアシスタント: gated by `mobile_os::has_online_features` (K0301 on Android),
/// always enabled on desktop, host-controlled when embedded in a browser host (`host::is_connected()`),
/// and enabled with browser-local connections + `fetch` in standalone browser mode.
pub fn available() -> bool {
    if !crate::mobile_os::has_online_features() {
        return false;
    }
    if cfg!(not(target_family = "wasm")) {
        true
    } else if crate::host::is_connected() {
        host_ai::available()
    } else {
        true
    }
}

pub mod aws;
pub mod chat;
pub mod chat_ui;
pub mod select;
pub mod host_ai;
pub mod host_chat;
#[cfg(not(target_family = "wasm"))]
pub mod folder;
pub mod host_folder;
pub mod host_document;
#[cfg(not(target_family = "wasm"))]
pub mod link;
/// The browser build has no link to an outside program (no `ibisOffice --mcp --running-app`): the events and states of a run go nowhere.
#[cfg(target_family = "wasm")]
pub mod link {
    use gpui_kit::App;
    use serde_json::Value;

    pub(crate) fn record(_: &App, _: &str, _: Value) {}
    pub(crate) fn set_state(_: &App, _: &str, _: &'static str) {}
    pub(crate) fn note_decision(_: &App, _: &str, _: bool) {}
    pub(crate) fn final_state(_: &App, _: &str) -> &'static str {
        "answered"
    }
}
#[cfg(target_family = "wasm")]
pub(crate) mod web_fetch;
pub mod client;
pub mod panel;
pub mod send_log;
pub mod usage_log;
pub mod tool_words;
pub mod tools;
pub mod settings_page;

#[cfg(test)]
mod failure_tests;

#[cfg(test)]
mod tests {
    /// The AIアシスタント is available on desktop, in standalone browser mode, and in host-embedded mode when the host enables it (K0110).
    #[test]
    fn ai229_entries_follow_available() {
        let expected = if cfg!(not(target_family = "wasm")) || !crate::host::is_connected() {
            true
        } else {
            super::host_ai::available()
        };
        assert_eq!(super::available(), expected);
        for screen in ["docx", "xlsx", "pptx"] {
            let source = std::fs::read_to_string(format!("{}/../ibis-office-{screen}/src/sidebars.rs", env!("CARGO_MANIFEST_DIR"))).expect("the table");
            let line = source.lines().find(|l| l.contains("sidebar_def!(\"sidebar.ai-assistant\"")).unwrap_or_else(|| panic!("{screen}: no row"));
            assert!(line.contains("available: ai_assistant"), "{screen}: the row follows `available()`");
        }
        let chrome = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/src/chrome.rs")).unwrap();
        assert!(chrome.contains("crate::ai::available().then("), "the title row's button follows it");
        let editor = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/src/editor.rs")).unwrap();
        assert!(editor.contains("crate::ai::available()"), "the key follows it");
    }
}
