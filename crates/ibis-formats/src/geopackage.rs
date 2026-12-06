// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
use crate::Error;

/// GeoPackage 1.2+ and the older 1.0/1.1 application identifiers.
pub fn is_geopackage(data: &[u8]) -> bool {
    data.starts_with(b"SQLite format 3\0")
        && matches!(data.get(68..72), Some(b"GPKG" | b"GP10" | b"GP11"))
}

pub fn to_markdown(data: &[u8]) -> Result<String, Error> {
    preview(data).map(|(markdown, _)| markdown)
}

pub fn to_svg(data: &[u8]) -> Result<Option<String>, Error> {
    preview(data).map(|(_, svg)| svg)
}

pub(crate) fn preview(data: &[u8]) -> Result<(String, Option<String>), Error> {
    if !is_geopackage(data) {
        return Err(Error::new(
            "GeoPackage: invalid SQLite header or application ID",
        ));
    }
    #[cfg(all(any(target_os = "macos", target_os = "windows", target_os = "linux"), feature = "geopackage-sqlite"))]
    return desktop::preview(data);
    #[cfg(not(all(any(target_os = "macos", target_os = "windows", target_os = "linux"), feature = "geopackage-sqlite")))]
    Err(Error::new("GeoPackage preview requires the desktop app with geopackage-sqlite feature"))
}

#[cfg(all(any(target_os = "macos", target_os = "windows", target_os = "linux"), feature = "geopackage-sqlite"))]
mod desktop;
