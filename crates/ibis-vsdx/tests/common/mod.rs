// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork (contributed under the ibisOffice CLA, https://github.com/ibisjp/ibis-office/issues/292)
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Locate the downloaded Visio corpus or the attributed sample drawings in `tests/fixtures/`.
//! `VSDX_SAMPLES_DIR` can point to an explicit corpus. A test whose drawing is missing says so and returns.
#![allow(dead_code)]

use std::path::PathBuf;

pub fn samples_dir() -> PathBuf {
    std::env::var_os("VSDX_SAMPLES_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../test/vsdx-samples"))
}

/// The drawing `name`, or `None` (after telling how to fetch it).
pub fn try_sample(name: &str) -> Option<Vec<u8>> {
    let path = samples_dir().join(name);
    let bytes = std::fs::read(&path).or_else(|error| {
        if error.kind() == std::io::ErrorKind::NotFound
            && std::env::var_os("VSDX_SAMPLES_DIR").is_none()
        {
            let bundled = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
            return std::fs::read(bundled.join(name));
        }
        Err(error)
    });
    match bytes {
        Ok(bytes) => Some(bytes),
        Err(_) => {
            eprintln!("skipped: {} is missing (run scripts/test-data/fetch-vsdx-samples.sh)", path.display());
            None
        }
    }
}

/// A drawing's path: the environment variable `var` when set, else `name` in the samples folder.
pub fn sample_path(var: &str, name: &str) -> Option<PathBuf> {
    if let Some(path) = std::env::var_os(var) {
        return Some(PathBuf::from(path));
    }
    let path = samples_dir().join(name);
    if path.exists() {
        Some(path)
    } else {
        eprintln!("skipped: {} is missing (run scripts/test-data/fetch-vsdx-samples.sh)", path.display());
        None
    }
}

/// The folder with the Apache POI drawings (`test.vsdx`, `test_text_extraction.vsdx`).
pub fn corpus_dir() -> Option<PathBuf> {
    let dir = std::env::var_os("VSDX_VISIO_CORPUS_DIR").map(PathBuf::from).unwrap_or_else(samples_dir);
    if dir.join("test.vsdx").exists() {
        Some(dir)
    } else {
        eprintln!("skipped: {} has no test.vsdx (run scripts/test-data/fetch-vsdx-samples.sh)", dir.display());
        None
    }
}

/// The drawing `name` as bytes that live for the whole test run.
pub fn sample(name: &str) -> Option<&'static [u8]> {
    try_sample(name).map(|bytes| &*Box::leak(bytes.into_boxed_slice()))
}
