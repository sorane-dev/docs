# SPDX-License-Identifier: AGPL-3.0-only
# Copyright (c) ibis inc.
# Additional terms under AGPL-3.0 section 7(b): see NOTICE.
#
# The package of ibisOffice for flake.nix. Based on the package that masanork
# proposed for nixpkgs (github.com/NixOS/nixpkgs/pull/591630, issue #269).
{
  lib,
  rustPlatform,
  pkg-config,
  makeWrapper,
  aws-lc,
  fontconfig,
  freetype,
  libxcb,
  libxkbcommon,
  sqlite,
  vulkan-loader,
  wayland,
  libglvnd,
  version,
  src,
}:

rustPlatform.buildRustPackage {
  pname = "ibisoffice";
  inherit version src;

  cargoLock = {
    lockFile = ./Cargo.lock;
    outputHashes = {
      # The Send workspace crates share one pinned Git source.
      "send-client-0.1.0" = "sha256-mbbLb1E+8/8cPslho/ObuQ9jcTnBEbovQ88wMSGD/A0=";
      # This crate is pinned to the Mark v0.10.0 release commit.
      "sorane-gov-xml-0.1.0" = "sha256-q6C3pUT0ju+0DEzIKF9EekQrolGbegTaGSMfj8g5YP8=";
    };
  };

  cargoBuildFlags = [
    "-p"
    "ibis-office-app"
  ];
  # The tests (scenarios) read documents that are not in the public tree.
  doCheck = false;

  nativeBuildInputs = [
    pkg-config
    makeWrapper
  ];
  buildInputs = [
    aws-lc
    fontconfig
    freetype
    libxcb
    libxkbcommon
    sqlite
    wayland
  ];

  # The distribution's profile (scripts/dist-profile.sh).
  env = {
    CARGO_PROFILE_RELEASE_INCREMENTAL = "false";
    CARGO_PROFILE_RELEASE_LTO = "false";
  };

  postInstall = ''
    install -Dm644 crates/ibis-office-app/linux/ibisoffice.desktop \
      "$out/share/applications/ibisoffice.desktop"
    install -Dm644 crates/ibis-office-app/linux/jp.ne.ibis.ibisOffice.metainfo.xml \
      "$out/share/metainfo/jp.ne.ibis.ibisOffice.metainfo.xml"
    for size in 16 24 32 48 256; do
      install -Dm644 "crates/ibis-office-shell/logo/png/ico/ibisOffice_icon_win_''${size}px_transparent.png" \
        "$out/share/icons/hicolor/''${size}x''${size}/apps/ibisoffice.png"
    done
    install -Dm644 -t "$out/share/ibisOffice/artborders" \
      crates/ibis-formats/data/artborders/{OfficeOpenXML-WordprocessingMLArtBorders.zip,ECMA-NOTICE.txt}
    install -Dm644 -t "$out/share/doc/ibisOffice" LICENSE NOTICE COMMERCIAL-LICENSE.md
    install -Dm644 crates/ibis-office-app/linux/license.md "$out/share/doc/ibisOffice/third-party-licenses.md"
    install -Dm644 crates/ibis-office-render/fonts/carlito/OFL.txt "$out/share/doc/ibisOffice/Carlito-OFL.txt"
    wrapProgram "$out/bin/ibisOffice" \
      --prefix LD_LIBRARY_PATH : "${
        lib.makeLibraryPath [
          libglvnd
          vulkan-loader
          wayland
        ]
      }"
  '';

  meta = {
    description = "Office suite for documents, spreadsheets, and presentations";
    homepage = "https://github.com/ibisjp/ibis-office";
    license = lib.licenses.agpl3Only;
    mainProgram = "ibisOffice";
    platforms = [
      "x86_64-linux"
      "aarch64-linux"
    ];
  };
}
