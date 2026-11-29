#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-only
# Cross-build sorane-pocket for M5Stack Cardputer Zero (aarch64-unknown-linux-gnu)
# and optionally package it as an arm64 .deb for APPLaunch.
#
# Usage:
#   ./build-cardputer-zero.sh              # Wayland/X11 (winit + software renderer)
#   ./build-cardputer-zero.sh --linuxkms   # Direct DRM/KMS + libinput (plus winit)
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/../../../.." && pwd)"
cd "$ROOT_DIR"

TARGET="aarch64-unknown-linux-gnu"
FEATURES=""
if [[ "${1:-}" == "--linuxkms" ]]; then
    FEATURES="--features linuxkms"
fi

if ! rustup target list --installed | grep -q "^${TARGET}$"; then
    echo "Installing Rust target ${TARGET}..."
    rustup target add "${TARGET}"
fi

if ! command -v aarch64-linux-gnu-gcc >/dev/null 2>&1; then
    echo "error: aarch64-linux-gnu-gcc not found. Install gcc-aarch64-linux-gnu." >&2
    exit 1
fi

export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER="aarch64-linux-gnu-gcc"
export PKG_CONFIG_ALLOW_CROSS=1

echo "Building sorane-pocket for ${TARGET} ${FEATURES}..."
cargo build --release --target "${TARGET}" -p sorane-pocket ${FEATURES}

BIN="target/${TARGET}/release/sorane-pocket"
OUT_DIR="target/cardputer-zero"
PKG_ROOT="${OUT_DIR}/deb-root"
rm -rf "${PKG_ROOT}"
mkdir -p "${PKG_ROOT}/DEBIAN" \
         "${PKG_ROOT}/usr/bin" \
         "${PKG_ROOT}/usr/share/APPLaunch/applications" \
         "${PKG_ROOT}/usr/share/applications"

cp "${BIN}" "${PKG_ROOT}/usr/bin/sorane-pocket"
if command -v aarch64-linux-gnu-strip >/dev/null 2>&1; then
    aarch64-linux-gnu-strip --strip-unneeded "${PKG_ROOT}/usr/bin/sorane-pocket"
fi
chmod 0755 "${PKG_ROOT}/usr/bin/sorane-pocket"

cp "crates/sorane-pocket/packaging/cardputer-zero/sorane-pocket.desktop" \
   "${PKG_ROOT}/usr/share/APPLaunch/applications/sorane-pocket.desktop"
cp "crates/sorane-pocket/packaging/cardputer-zero/sorane-pocket.desktop" \
   "${PKG_ROOT}/usr/share/applications/sorane-pocket.desktop"

VERSION=$(awk -F'\t' '$1 == "Linux" { sub(/\r$/, "", $2); print $2 }' crates/build-version.txt || echo "0.8.0")
cat > "${PKG_ROOT}/DEBIAN/control" <<EOF
Package: sorane-pocket
Version: ${VERSION}
Section: editors
Priority: optional
Architecture: arm64
Recommends: fonts-noto-cjk | fonts-ipafont-gothic | fonts-takao-gothic
Maintainer: sorane-dev <2642715+masanork@users.noreply.github.com>
Description: Lightweight 320x170 document viewer and Markdown editor for Cardputer Zero
 Powered by soraneDocs / ibisOffice pure-Rust document crates and Slint software renderer.
EOF

if command -v dpkg-deb >/dev/null 2>&1; then
    DEB_OUT="${OUT_DIR}/sorane-pocket_${VERSION}_arm64.deb"
    dpkg-deb --build "${PKG_ROOT}" "${DEB_OUT}"
    echo "Built package: ${DEB_OUT}"
else
    echo "dpkg-deb not found; staged files in ${PKG_ROOT}"
fi
