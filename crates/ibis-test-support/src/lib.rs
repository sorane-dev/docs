// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Helpers shared by the tests.
//!
//! Many tests read documents from folders that are not distributed with the source (`test/editing`, `test/zoom-sample`,
//! `test/github-issue`: files of users and of issues; `test/corpus-report/pptx` and `xlsx` and most of
//! `test/corpus-report/docx`: the smallest files of the corpus comparison). Where such a folder is not checked out, the test is skipped
//! with a message instead of failing on its first read, like `IBIS_PRIVATE_PPTX` in `ibis-eot`'s tests. Where the folder
//! is present the test runs as before. Set `IBIS_REQUIRE_PRIVATE_FIXTURES=1` to make a missing folder fail the test
//! (for a machine that is expected to have them).

use std::path::{Path, PathBuf};

/// The folders of private fixtures, relative to the repository root.
pub const PRIVATE_FIXTURE_DIRS: [&str; 5] =
    ["test/editing", "test/zoom-sample", "test/github-issue", "test/corpus-report/pptx", "test/corpus-report/xlsx"];

/// The repository root (this crate is `crates/ibis-test-support`).
pub fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The first of `dirs` (folders or single files, relative to the repository root) that is not present, if any.
pub fn missing_fixture_dir<'a>(dirs: &[&'a str]) -> Option<&'a str> {
    dirs.iter().copied().find(|dir| !repo_root().join(dir).exists())
}

/// Whether every folder (or file) of `dirs` is present. When one is missing it prints why the test is skipped (or panics when
/// `IBIS_REQUIRE_PRIVATE_FIXTURES` is set), naming the test `test`.
pub fn private_fixtures_present(test: &str, dirs: &[&str]) -> bool {
    let Some(missing) = missing_fixture_dir(dirs) else { return true };
    if std::env::var_os("IBIS_REQUIRE_PRIVATE_FIXTURES").is_some_and(|v| !v.is_empty() && v != "0") {
        panic!("{test}: the private fixture {missing} is not present (IBIS_REQUIRE_PRIVATE_FIXTURES is set)");
    }
    eprintln!("skipped: {test}: the private fixture {missing} is not present (not distributed with the source)");
    false
}

/// Returns from the test early (skips it) when one of the private fixture folders is not present.
///
/// ```ignore
/// #[test]
/// fn reads_a_users_file() {
///     ibis_test_support::require_private_fixtures!("test/editing");
///     // …
/// }
/// ```
///
/// A single file can be named in place of a folder, for a folder that is only partly distributed:
/// `require_private_fixtures!("test/corpus-report/docx/dropdown.docx")`.
///
/// A test that returns a value gives it after the folders: `require_private_fixtures!("test/editing"; Ok(()))`.
#[macro_export]
macro_rules! require_private_fixtures {
    ($($dir:literal),+ $(,)?) => {
        $crate::require_private_fixtures!($($dir),+ ; ())
    };
    ($($dir:literal),+ ; $ret:expr) => {
        if !$crate::private_fixtures_present(concat!(file!(), ":", line!()), &[$($dir),+]) {
            return $ret;
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_that_exists_is_present() {
        assert_eq!(missing_fixture_dir(&["crates", "test/fixtures"]), None);
        assert!(private_fixtures_present("t", &["crates"]));
    }

    #[test]
    fn a_file_can_be_named_too() {
        assert_eq!(missing_fixture_dir(&["Cargo.toml", "Cargo.toml.missing"]), Some("Cargo.toml.missing"));
    }

    #[test]
    fn a_missing_folder_is_named() {
        assert_eq!(missing_fixture_dir(&["crates", "test/no-such-folder"]), Some("test/no-such-folder"));
    }

    fn skipped() -> u32 {
        require_private_fixtures!("test/no-such-folder"; 0);
        1
    }

    #[test]
    fn the_macro_returns_early() {
        if std::env::var_os("IBIS_REQUIRE_PRIVATE_FIXTURES").is_none() {
            assert_eq!(skipped(), 0);
        }
    }
}
