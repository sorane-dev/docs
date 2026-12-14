// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork (contributed under the ibisOffice CLA, https://github.com/ibisjp/ibis-office/issues/247)
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! iOS platform backend of GPUI (empty on any other target, so that the workspace checks everywhere).
#![cfg(target_os = "ios")]
mod bridge;
mod dispatcher;
mod display;
mod platform;
mod window;

pub use bridge::{
    KeyboardInfo, KeyboardKind, has_original, hide_keyboard, hw_ec_public_key, hw_ec_sign,
    hw_storage_key, keyboard, load_google_session, make_non_null_view, nfc_close,
    nfc_is_available, nfc_transceive, nfc_wait_for_tag, pick_image_file_for_open,
    pick_photo_for_open, refresh_from_original, release_working_copy, set_edge_colors,
    set_keyboard_type, store_google_session, sync_saved_file,
};
pub use platform::{IosPlatform, headless_text_system};
