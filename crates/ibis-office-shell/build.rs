// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Embeds the bundled icons (`icons/material/*.svg` and `icons/ibis/*.svg` of this crate, where the app's
//! resources are kept: tasks/doc/crate-split-plan.md, 12.4) into the shell, so it serves them from memory on every
//! platform (see `icons.rs`).
//!
//! It also gives the version the app shows (`IBIS_VERSION`, from build-version.txt) and sets `cfg(headless_export)` where the
//! export is built: with the `export` feature, on macOS, Windows and Linux, where GPUI draws without a window (the same
//! rule as ibis-office-app's and ibis-office-render's build.rs).
//!
//! And it makes the menu layout's Rust tables (`menu_layout_data.rs` in `OUT_DIR`) from `menu-layout/*.tsv`, the one place
//! that says where a menu line is (K0283): a mistake in a table (a kind it does not know, a path to a submenu that is not open) stops
//! the build.

use std::fmt::Write as _;
use std::path::Path;

#[path = "build_menu_layout.rs"]
mod menu_layout_gen;

fn main() {
    app_version();
    build_identity();
    third_party_notices();
    menu_layout();
    let resources = Path::new(env!("CARGO_MANIFEST_DIR")).join("icons");
    let dir = resources.join("material");
    println!("cargo:rerun-if-changed={}", dir.display());
    // The icons drawn for ibisOffice itself (icons/ibis/*.svg: line samples for the border styles, the merge menu) are
    // named "ibis/<file>".
    let own = resources.join("ibis");
    println!("cargo:rerun-if-changed={}", own.display());
    let list = |dir: &Path, prefix: &str| -> Vec<(String, std::path::PathBuf)> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
            .flatten()
            .filter_map(|e| e.file_name().to_str().and_then(|n| n.strip_suffix(".svg")).map(str::to_string))
            .collect();
        names.sort();
        names.into_iter().map(|n| (format!("{prefix}{n}"), dir.join(format!("{n}.svg")))).collect()
    };
    let mut out = String::from("/// The bundled icons, by name (file name without `.svg`; the ones drawn for ibisOffice: `ibis/<file name>`).\npub(crate) static MATERIAL_ICONS: &[(&str, &[u8])] = &[\n");
    for (name, path) in list(&dir, "").into_iter().chain(list(&own, "ibis/")) {
        writeln!(out, "    ({name:?}, include_bytes!({:?})),", path.display().to_string()).unwrap();
    }
    out.push_str("];\n");
    let dest = Path::new(&std::env::var("OUT_DIR").unwrap()).join("material_icons.rs");
    std::fs::write(dest, out).unwrap();

    let target = |name: &str| std::env::var(name).unwrap_or_default();
    let os = target("CARGO_CFG_TARGET_OS");
    if os == "macos" {
        build_card_passkey(&target("CARGO_CFG_TARGET_ARCH"));
    }
    println!("cargo::rustc-check-cfg=cfg(headless_export)");
    if std::env::var_os("CARGO_FEATURE_EXPORT").is_some() && (os == "macos" || os == "windows" || os == "linux") {
        println!("cargo::rustc-cfg=headless_export");
    }
}

fn build_card_passkey(arch: &str) {
    use std::process::Command;
    let source = "src/card_evidence/passkey_mac.m";
    println!("cargo:rerun-if-changed={source}");
    let output = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    let object = output.join("docs_card_passkey.o");
    let archive = output.join("libdocs_card_passkey.a");
    let arch = if arch == "aarch64" { "arm64" } else { arch };
    println!("cargo:rerun-if-env-changed=MACOSX_DEPLOYMENT_TARGET");
    let minimum = std::env::var("MACOSX_DEPLOYMENT_TARGET").unwrap_or_else(|_| {
        if arch == "arm64" { "11.0" } else { "10.12" }.to_owned()
    });
    let status = Command::new("xcrun")
        .args(["--sdk", "macosx", "clang", "-fobjc-arc", "-arch", arch])
        .arg(format!("-mmacosx-version-min={minimum}"))
        .args(["-c", source, "-o"])
        .arg(&object)
        .status()
        .expect("run clang for the native Passkey bridge");
    assert!(status.success(), "Could not compile the native Passkey bridge");
    let status = Command::new("xcrun")
        .args(["ar", "crs"])
        .arg(&archive)
        .arg(object)
        .status()
        .expect("archive the native Passkey bridge");
    assert!(status.success(), "Could not archive the native Passkey bridge");
    println!("cargo:rustc-link-search=native={}", output.display());
    println!("cargo:rustc-link-lib=static=docs_card_passkey");
    println!("cargo:rustc-link-lib=framework=AuthenticationServices");
    println!("cargo:rustc-link-lib=framework=Security");
}

/// The version the app shows (`IBIS_VERSION`), the one build-version.txt (at the top of the repository: a platform, a tab and its
/// version, per line) gives the platform built for: Windows, macOS, Linux or wasm. The same as ibis-office-app's build.rs.
fn app_version() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../build-version.txt");
    println!("cargo:rerun-if-changed={}", path.display());
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let target = |name: &str| std::env::var(name).unwrap_or_default();
    let platform = match (target("CARGO_CFG_TARGET_OS").as_str(), target("CARGO_CFG_TARGET_FAMILY").as_str()) {
        ("windows", _) => "Windows",
        ("macos", _) => "macOS",
        ("linux", _) => "Linux",
        ("android", _) => "Android",
        ("ios", _) => "iOS",
        (_, "wasm") => "wasm",
        (os, _) => panic!("build-version.txt has no line for {os}"),
    };
    let version = text
        .lines()
        .filter_map(|line| line.trim_end_matches('\r').split_once('\t'))
        .find(|(name, _)| name.trim() == platform)
        .map(|(_, version)| version.trim().to_string())
        .unwrap_or_else(|| panic!("build-version.txt has no {platform} line"));
    println!("cargo:rustc-env=IBIS_VERSION={version}");
}

/// Embed display-only provenance. A source archive without Git remains buildable.
fn build_identity() {
    use std::process::Command;
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let git = |args: &[&str]| -> Option<String> {
        let output = Command::new("git").current_dir(&root).args(args).output().ok()?;
        output.status.success().then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
    };
    println!("cargo:rerun-if-env-changed=IBIS_BUILD_BRANCH");
    let Some(top) = git(&["rev-parse", "--show-toplevel"]) else { return };
    if std::fs::canonicalize(&root).ok() != std::fs::canonicalize(top).ok() { return; }
    let Some(commit) = git(&["rev-parse", "--short=12", "HEAD"]) else { return };
    let branch = std::env::var("IBIS_BUILD_BRANCH").ok().filter(|s| !s.is_empty())
        .or_else(|| git(&["symbolic-ref", "--quiet", "--short", "HEAD"]))
        .unwrap_or_else(|| "detached".into());
    // Git metadata may live outside the worktree (including linked worktrees).
    for name in ["HEAD", "index", "shallow"] {
        if let Some(path) = git(&["rev-parse", "--path-format=absolute", "--git-path", name]) {
            if Path::new(&path).exists() {
                println!("cargo:rerun-if-changed={path}");
            }
        }
    }
    if let Some(reference) = git(&["symbolic-ref", "--quiet", "HEAD"]) {
        if let Some(path) = git(&["rev-parse", "--path-format=absolute", "--git-path", &reference]) {
            println!("cargo:rerun-if-changed={path}");
        }
    }
    // Track versioned files so Cargo refreshes the dirty indicator when they change.
    if let Some(files) = git(&["ls-files", "-z"]) {
        for file in files.split('\0').filter(|file| !file.is_empty()) {
            println!("cargo:rerun-if-changed={}", root.join(file).display());
        }
    }
    let state = match git(&["status", "--porcelain", "--untracked-files=no"]) {
        Some(status) if status.is_empty() => "",
        Some(_) => " · dirty",
        None => " · status unknown",
    };
    if git(&["rev-parse", "--is-shallow-repository"]).as_deref() == Some("false") {
        if let Some(number) = git(&["rev-list", "--first-parent", "--count", "HEAD"]).and_then(|n| n.parse::<u64>().ok()) {
            println!("cargo:rustc-env=IBIS_BUILD_NUMBER={number}");
        }
    }
    let branch = branch.replace(['\r', '\n'], " ");
    println!("cargo:rustc-env=IBIS_BUILD_IDENTITY={branch} · {commit}{state}");
}


/// Embed the same notices that the packaging scripts ship as a readable file.
fn third_party_notices() {
    let key = "IBIS_THIRD_PARTY_NOTICES";
    println!("cargo:rerun-if-env-changed={key}");
    let dest = Path::new(&std::env::var("OUT_DIR").unwrap()).join("third-party-notices.md");
    if let Some(source) = std::env::var_os(key) {
        let source = Path::new(&source);
        println!("cargo:rerun-if-changed={}", source.display());
        std::fs::copy(source, dest).expect("copy packaged third-party notices");
    } else {
        std::fs::write(dest, "").expect("write development notice placeholder");
    }
}

/// The files of the layout, in the order they are read (a `from` line names a file read before it).
// ext-list-ok: names of screens (`menu-layout/<name>.tsv`), not extensions of documents
const MENU_LAYOUT_FILES: [&str; 6] = ["doc", "sheet", "slide", "pdf", "vsdx", "contexts"];

/// `menu-layout/*.tsv` -> `OUT_DIR/menu_layout_data.rs` (K0283; how a table is written: `build_menu_layout.rs`).
fn menu_layout() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let dir = root.join("menu-layout");
    println!("cargo:rerun-if-changed={}", dir.display());
    let read = |path: &Path| {
        println!("cargo:rerun-if-changed={}", path.display());
        std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
    };
    let menus = menu_layout_gen::enum_variants(&read(&root.join("src/chrome.rs")), "MenuId");
    let contexts = menu_layout_gen::enum_variants(&read(&root.join("src/menu_context.rs")), "ContextMenu");
    let menus: Vec<&str> = menus.iter().map(String::as_str).filter(|m| *m != "Commands").collect();
    let contexts: Vec<&str> = contexts.iter().map(String::as_str).collect();
    let texts: Vec<(String, String)> = MENU_LAYOUT_FILES
        .iter()
        .map(|f| {
            let path = dir.join(format!("{f}.tsv"));
            (format!("crates/ibis-office-shell/menu-layout/{f}.tsv"), read(&path))
        })
        .collect();
    let files: Vec<(&str, &str, &str)> = MENU_LAYOUT_FILES.iter().zip(&texts).map(|(f, (p, t))| (*f, p.as_str(), t.as_str())).collect();
    let names = menu_layout_gen::Names { menus: &menus, contexts: &contexts };
    let out = menu_layout_gen::generate(&files, &names).unwrap_or_else(|e| panic!("the menu layout (K0283): {e}"));
    let dest = Path::new(&std::env::var("OUT_DIR").unwrap()).join("menu_layout_data.rs");
    std::fs::write(dest, out).unwrap();
}
