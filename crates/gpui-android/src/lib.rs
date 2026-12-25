// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork (contributed under the ibisOffice CLA, https://github.com/ibisjp/ibis-office/issues/247)
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Android platform backend of GPUI (empty on any other target but for `appearance`, `input`, `keyboard_check`, `main_queue` and `splash`, so that the workspace checks and unit-tests everywhere).
pub mod appearance;
pub mod input;
pub mod keyboard_check;
pub mod main_queue;
pub mod splash;
#[cfg(target_os = "android")]
mod dispatcher;
#[cfg(target_os = "android")]
mod display;
#[cfg(target_os = "android")]
mod ime_key;
#[cfg(target_os = "android")]
mod jni_bridge;
#[cfg(target_os = "android")]
mod platform;
#[cfg(target_os = "android")]
mod window;

#[cfg(target_os = "android")]
pub use android_activity;
#[cfg(target_os = "android")]
pub use jni_bridge::{
    KeyboardInfo, KeyboardKind, SafeAreaFn, drain_gemini_live_events, drain_speech_events,
    has_original, hide_keyboard, hide_splash, hw_ec_public_key, hw_ec_sign, hw_storage_key,
    keyboard, load_google_session, move_task_to_back, nfc_close, nfc_is_available, nfc_transceive,
    nfc_wait_for_tag, open_settings_screen, original_place, pick_image_file_for_open,
    pick_photo_for_open, refresh_from_original, release_working_copy, run_local_assistant,
    safe_area, sdk_int, send_gemini_live_json, set_edge_colors, set_full_screen,
    set_gemini_live_muted, set_input_type, set_safe_area_fn, share_text, speech_capabilities,
    speech_speak, speech_start_listen, speech_stop_listen, speech_stop_speak, start_gemini_live,
    stop_gemini_live, store_google_session, sync_saved_file,
};
#[cfg(target_os = "android")]
pub use platform::AndroidPlatform;

#[cfg(target_os = "android")]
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
