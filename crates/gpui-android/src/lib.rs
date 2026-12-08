// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork (contributed under the ibisOffice CLA, https://github.com/ibisjp/ibis-office/issues/247)
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Android platform backend of GPUI (empty on any other target, so that the workspace checks everywhere).
#![cfg(target_os = "android")]
mod dispatcher;
mod display;
mod ime_key;
mod jni_bridge;
mod platform;
mod window;

pub use android_activity;
pub use jni_bridge::{
    KeyboardInfo, KeyboardKind, SafeAreaFn, drain_gemini_live_events, hide_keyboard,
    hw_ec_public_key, hw_ec_sign, hw_storage_key, keyboard, load_google_session, nfc_close,
    nfc_is_available, nfc_transceive, nfc_wait_for_tag, safe_area, send_gemini_live_json,
    set_gemini_live_muted, set_safe_area_fn, run_local_assistant, share_text, speech_capabilities,
    speech_speak, speech_start_listen, speech_stop_listen, speech_stop_speak, drain_speech_events,
    start_gemini_live, stop_gemini_live, store_google_session, sync_saved_file,
};
pub use jni_bridge::{hide_splash, move_task_to_back, open_settings_screen, sdk_int, set_edge_colors, set_input_type};
pub use platform::AndroidPlatform;

pub fn init_logging() {
    android_logger::init_once(
        android_logger::Config::default()
            .with_max_level(log::LevelFilter::Info)
            .with_tag("ibisOffice"),
    );
    std::panic::set_hook(Box::new(|info| {
        log::error!("RUST PANIC: {info}");
    }));
}
