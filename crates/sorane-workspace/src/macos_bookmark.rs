// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use std::ffi::{CStr, CString, OsStr};
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};
use std::ptr::NonNull;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use objc2::rc::{Retained, autoreleasepool};
use objc2_foundation::{
    NSData, NSURL, NSURLBookmarkCreationOptions, NSURLBookmarkResolutionOptions,
};

/// Capture access while the user's file or folder selection still grants it.
pub(crate) fn create(path: &Path, is_dir: bool) -> Option<String> {
    if !path.is_absolute() {
        return None;
    }
    let path = CString::new(path.as_os_str().as_bytes()).ok()?;
    autoreleasepool(|_| {
        // SAFETY: The NUL-terminated filesystem path lives through the call.
        let url = unsafe {
            NSURL::fileURLWithFileSystemRepresentation_isDirectory_relativeToURL(
                NonNull::new(path.as_ptr().cast_mut())?,
                is_dir,
                None,
            )
        };
        let data = url
            .bookmarkDataWithOptions_includingResourceValuesForKeys_relativeToURL_error(
                NSURLBookmarkCreationOptions::WithSecurityScope,
                None,
                None,
            )
            .ok()?;
        Some(STANDARD.encode(data.to_vec()))
    })
}

/// Holds access for the restored workspace, including background reads, file watching,
/// and lazy tabs that can be reopened after the initial restore.
pub(crate) struct Access(Retained<NSURL>);

impl Access {
    pub(crate) fn resolve(bookmark: &str) -> Option<(PathBuf, Self)> {
        let bytes = STANDARD.decode(bookmark).ok()?;
        autoreleasepool(|_| {
            let data = NSData::with_bytes(&bytes);
            // SAFETY: No staleness out parameter is needed. The next session snapshot
            // creates a fresh bookmark from the resolved path, including for moved files.
            let url = unsafe {
                NSURL::URLByResolvingBookmarkData_options_relativeToURL_bookmarkDataIsStale_error(
                    &data,
                    NSURLBookmarkResolutionOptions::WithSecurityScope
                        | NSURLBookmarkResolutionOptions::WithoutUI
                        | NSURLBookmarkResolutionOptions::WithoutMounting,
                    None,
                    std::ptr::null_mut(),
                )
            }
            .ok()?;
            // SAFETY: The NSURL was resolved with security scope, and every successful
            // start is paired with a stop in Drop.
            if !url.isFileURL() || !unsafe { url.startAccessingSecurityScopedResource() } {
                return None;
            }
            let access = Self(url);
            // SAFETY: Foundation returns a NUL-terminated representation valid while
            // the URL is alive. Copy the path before leaving the autorelease pool.
            let path = unsafe { CStr::from_ptr(access.0.fileSystemRepresentation().as_ptr()) };
            Some((PathBuf::from(OsStr::from_bytes(path.to_bytes())), access))
        })
    }
}

impl Drop for Access {
    fn drop(&mut self) {
        // SAFETY: Access is constructed only after successfully starting this scope.
        unsafe { self.0.stopAccessingSecurityScopedResource() };
    }
}
