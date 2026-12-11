#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-only
# Copyright (c) ibis inc.
# Additional terms under AGPL-3.0 section 7(b): see NOTICE.
# Sourced by the scripts that build what is distributed (bundle-macos.sh, bundle-linux.sh, bundle-flatpak.sh, build-web.sh;
# bundle-windows.ps1 sets the same two variables), before their `cargo build`.
#
# The root Cargo.toml's [profile.release] is the development setting (incremental on: a rebuild after a change is about 40
# percent faster, tasks/doc/reports/2026-11-09-mac-build-timing.md). Distribution builds disable incremental compilation,
# keep Cargo's default LTO (`false`: thin-local within each crate; cross-crate thin LTO at opt-level=3 slightly grew code
# via extra inlining while adding 10-30+ minutes to CI builds), and strip symbol tables without changing generated machine
# code. Callers can override any variable explicitly (e.g., build-web.sh unsets strip to preserve wasm-bindgen custom
# sections, and build-ios.sh strips the final linked Mach-O executable).
export CARGO_PROFILE_RELEASE_INCREMENTAL="${CARGO_PROFILE_RELEASE_INCREMENTAL:-false}"
export CARGO_PROFILE_RELEASE_LTO="${CARGO_PROFILE_RELEASE_LTO:-false}"
export CARGO_PROFILE_RELEASE_STRIP="${CARGO_PROFILE_RELEASE_STRIP:-symbols}"
# What is distributed does not show the lines of the menu design that are not made yet (grey, "(開発中)"): the app reads this at
# compile time (`show_planned` in crates/ibis-office-shell/src/menu_layout.rs; cargo builds the crate again when it changes).
# A development build (no variable) shows them. IBIS_OFFICE_PLANNED=1 / 0 in the environment of the running app overrides either.
export IBIS_OFFICE_DIST=1
# GitHub #357: what is distributed for macOS (and Linux) has its symbol table dropped (`symbols`: the local and debug symbols; the executable's size drops by a fifth,
# the machine code is the same). The caller can override it from the environment (`CARGO_PROFILE_RELEASE_STRIP=none` for a distribution build of a debug build). The
# everyday builds (`bundle-macos.sh --quick`) and the Web build (wasm-bindgen reads the custom sections) unset it: they are not stripped. The symbols for reading a crash
# are kept apart by bundle-macos.sh --release (a .dSYM, in work/dsym/<version>/; not in the repository, not in what is distributed).
export CARGO_PROFILE_RELEASE_STRIP="${CARGO_PROFILE_RELEASE_STRIP:-symbols}"
