// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Platform clock helper for `ibis-formats`.
//!
//! `std::time::SystemTime::now()` panics on `wasm32-unknown-unknown`, so the
//! browser target reads `js_sys::Date::now()` instead.
#![allow(clippy::disallowed_methods)]

/// Seconds since 1970-01-01T00:00:00Z, or `None` if the clock is unavailable.
pub(crate) fn unix_secs() -> Option<i64> {
    #[cfg(not(target_family = "wasm"))]
    {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()
            .map(|d| d.as_secs() as i64)
    }
    #[cfg(target_family = "wasm")]
    {
        let ms = js_sys::Date::now();
        if ms.is_finite() && ms >= 0.0 {
            Some((ms / 1000.0) as i64)
        } else {
            None
        }
    }
}
