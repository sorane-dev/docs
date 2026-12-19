#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-only
# Copyright (c) ibis inc.
# Additional terms under AGPL-3.0 section 7(b): see NOTICE.
# Build the desktop version as a macOS app bundle:
#
#   scripts/bundle-macos.sh            debug build   (target/debug/soraneDocs.app)
#   scripts/bundle-macos.sh --release  release build (target/release/soraneDocs.app)
#   scripts/bundle-macos.sh --quick    the everyday release build (target/release/soraneDocs.app) for this Mac only:
#                                      the development profile (incremental) in target/release, so an up-to-date
#                                      target/release/ibisOffice is packed as it is (seconds) and a stale one is brought up
#                                      to date first. Its executable keeps this Mac's paths: never distribute it.
#
# A bare executable opened from Finder starts in Terminal; an .app bundle does not.
# UI icons and fonts are embedded in the executable; the bundle adds the app icon
# (crates/ibis-office-app/macos/AppIcon.icns, made by scripts/gen-macos-icon.sh), the
# third-party licences (Contents/Resources/Licenses), and the automatic update's
# ibisOfficeUpdater (Contents/MacOS).
set -euo pipefail
cd "$(dirname "$0")/.."
QUICK=
MAS=
for arg in "$@"; do
  case "$arg" in
    --quick) QUICK=1 ;;
    --mas) MAS=1 ;;
  esac
done
# The distribution keeps the release defaults (no incremental, default LTO); Cargo.toml's release profile is for development.
source scripts/dist-profile.sh
# --quick builds the everyday target/release, with the development profile (Cargo.toml) and the planned menu lines shown.
[[ -z $QUICK ]] || unset CARGO_PROFILE_RELEASE_INCREMENTAL CARGO_PROFILE_RELEASE_LTO CARGO_PROFILE_RELEASE_STRIP IBIS_OFFICE_DIST

PROFILE=debug
FLAGS=()
for arg in "$@"; do
  if [[ "$arg" == "--release" || -n $QUICK ]]; then PROFILE=release; FLAGS=(--release); fi
done

# The paths of this machine (the home folder, the repository) are not to go
# into the executable (Rust keeps source paths for panics and the like): they
# are rewritten to short relative ones, in a target directory of its own so
# that the everyday builds (target/debug, target/release) are not rebuilt by the flags.
export IBIS_THIRD_PARTY_NOTICES="$PWD/target/third-party-macos.md"
python3 scripts/check-gpui-hazards.py --self-test
python3 scripts/check-gpui-hazards.py
python3 scripts/gen-web-licenses.py macos
BUILD_PKGS=(-p ibis-office-app)
if [[ -z $MAS ]]; then
  BUILD_PKGS+=(-p ibis-office-updater)
fi
# CARGO_HOME and RUSTUP_HOME may be elsewhere than under $HOME (a build with another HOME, a CI machine): the prefixes come from them (GitHub #357, the debug symbols of a release).
# The last remap that matches wins: the repository's own prefix comes first, so that a CARGO_HOME inside the repository (a test build with its own CARGO_HOME) is still named crates.io, not ./<where it is>.
# One table of path-prefix pairs feeds both rustc (--remap-path-prefix) and C/C++/Objective-C/ASM via cc / clang (-ffile-prefix-map):
# both rustc and Apple clang apply the last matching mapping, so the repository prefix comes first and CARGO_HOME/RUSTUP_HOME follow
# (a CARGO_HOME inside the repository still maps to crates.io, not ./...).
REMAP_PAIRS=(
  "$(pwd)=."
  "${CARGO_HOME:-$HOME/.cargo}/registry/src=crates.io"
  "${CARGO_HOME:-$HOME/.cargo}/git/checkouts=git"
  "${RUSTUP_HOME:-$HOME/.rustup}=rustup"
)
REMAP=""
C_REMAP=""
for pair in "${REMAP_PAIRS[@]}"; do
  REMAP+="${REMAP:+ }--remap-path-prefix=$pair"
  C_REMAP+="${C_REMAP:+ }-ffile-prefix-map=$pair"
done
if [[ -n $QUICK ]]; then
  cargo build --release --locked "${BUILD_PKGS[@]}"
  BIN_DIR=target/release
elif [[ "$PROFILE" == release ]]; then
export IBIS_THIRD_PARTY_NOTICES="$PWD/target/third-party-macos.md"
python3 scripts/check-gpui-hazards.py --self-test
python3 scripts/check-gpui-hazards.py
python3 scripts/gen-web-licenses.py macos
BUILD_PKGS=(-p ibis-office-app)
if [[ -z $MAS ]]; then
  BUILD_PKGS+=(-p ibis-office-updater)
fi
  # The symbol table is dropped from what is distributed (dist-profile.sh, GitHub #357); the line tables and the function names go to a .dSYM beside the executable
  # (rustc runs dsymutil: split-debuginfo=packed), which is kept in work/dsym/<version>/ below for reading a crash log. The machine code does not change.
  # C/C++/ASM crates built via `cc` (e.g. ring) also receive C_REMAP via CFLAGS/CXXFLAGS/ASMFLAGS so their DWARF entries in the .dSYM carry no machine paths.
  RUSTFLAGS="$REMAP" CFLAGS="$C_REMAP" CXXFLAGS="$C_REMAP" ASMFLAGS="$C_REMAP" CARGO_TARGET_DIR=target/dist CARGO_PROFILE_RELEASE_DEBUG=line-tables-only CARGO_PROFILE_RELEASE_SPLIT_DEBUGINFO=packed cargo build --release --locked -p ibis-office-app -p ibis-office-updater
  BIN_DIR=target/dist/release
else
  cargo build --locked "${BUILD_PKGS[@]}"
  BIN_DIR=target/debug
fi

# The version shown for macOS, from build-version.txt (a platform, a tab and its
# version, per line).
VERSION=$(awk -F'\t' '$1 == "macOS" { sub(/\r$/, "", $2); print $2 }' crates/build-version.txt)
[[ -n $VERSION ]] || { echo "build-version.txt has no macOS line" >&2; exit 1; }
BUNDLE_VERSION="${MAS_BUNDLE_VERSION:-${MACOS_BUNDLE_VERSION:-$VERSION}}"

# GitHub #357: keep the .dSYM of the distribution's executables (outside the repository's tracked files and outside the .app).
if [[ "$PROFILE" == release && -z $QUICK ]]; then
  DSYM_DIR="work/dsym/$VERSION"
  mkdir -p "$DSYM_DIR"
  for d in "$BIN_DIR"/ibisOffice.dSYM "$BIN_DIR"/ibisOfficeUpdater.dSYM; do
    # cp -RL: cargo's file in target/dist/release is a link into deps/, which would be dangling once target/dist is cleaned. Relocations/*.yml (dsymutil's record of the
    # binary it read, with its absolute path) is not needed to read a crash log, and it holds the path of this machine: it is not kept.
    if [[ -d $d ]]; then rm -rf "$DSYM_DIR/$(basename "$d")"; cp -RL "$d" "$DSYM_DIR/"; rm -rf "$DSYM_DIR/$(basename "$d")/Contents/Resources/Relocations"; else echo "warning: $d was not made (no .dSYM kept for it)" >&2; fi
  done
fi

APP="target/$PROFILE/soraneDocs.app"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$BIN_DIR/ibisOffice" "$APP/Contents/MacOS/ibisOffice"
if [[ -z $MAS ]]; then
  # The automatic update (todo-fix #35): ibisOffice starts the ibisOfficeUpdater of
  # the NEW app it downloaded, which swaps the apps. It is inside the signed (and
  # notarized) app, so it cannot be swapped for another.
  cp "$BIN_DIR/ibisOfficeUpdater" "$APP/Contents/MacOS/ibisOfficeUpdater"
fi
cp crates/ibis-office-app/macos/AppIcon.icns "$APP/Contents/Resources/AppIcon.icns"
# The icons of the files ibisOffice opens (K0048): the blue document, green spreadsheet and orange presentation icons, which the
# document types below name (made by scripts/gen-doc-icons.py).
cp crates/ibis-office-app/icons/doc/document.icns "$APP/Contents/Resources/DocIcon.icns"
cp crates/ibis-office-app/icons/doc/spreadsheet.icns "$APP/Contents/Resources/SheetIcon.icns"
cp crates/ibis-office-app/icons/doc/presentation.icns "$APP/Contents/Resources/SlideIcon.icns"
# The third-party components in the app and the notices their licences ask
# for (made afresh from the dependencies), and Carlito's licence on its own
# (OFL-1.1 asks for it with the font).
mkdir -p "$APP/Contents/Resources/Licenses"
cp "$IBIS_THIRD_PARTY_NOTICES" "$APP/Contents/Resources/Licenses/license.md"
cp crates/ibis-office-render/fonts/carlito/OFL.txt "$APP/Contents/Resources/Licenses/Carlito-OFL.txt"
# The pictures of Word's art page borders: ECMA-376's zip, unmodified, with
# its notice (read when a document uses an art border; not in the executable).
mkdir -p "$APP/Contents/Resources/artborders"
cp crates/ibis-formats/data/artborders/OfficeOpenXML-WordprocessingMLArtBorders.zip crates/ibis-formats/data/artborders/ECMA-NOTICE.txt "$APP/Contents/Resources/artborders/"

BRAND_NAME=$(python3 -c "import json; print(json.load(open('brand.json'))['productName'])" 2>/dev/null || echo "soraneDocs")
BRAND_BUNDLE_ID=$(python3 -c "import json; print(json.load(open('brand.json'))['bundleId'])" 2>/dev/null || echo "dev.sorane.docs")
MIN_SYSTEM_VERSION="11.0"
if [[ -n $MAS ]]; then
  # Apple requires macOS 12.0+ deployment target for arm64-only Mac App Store submissions.
  MIN_SYSTEM_VERSION="12.0"
fi

cat > "$APP/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>CFBundleName</key>
	<string>$BRAND_NAME</string>
	<key>CFBundleDisplayName</key>
	<string>$BRAND_NAME</string>
	<key>CFBundleIdentifier</key>
	<string>$BRAND_BUNDLE_ID</string>
	<key>CFBundleIconFile</key>
	<string>AppIcon</string>
	<key>CFBundleExecutable</key>
	<string>ibisOffice</string>
	<key>CFBundlePackageType</key>
	<string>APPL</string>
	<key>CFBundleVersion</key>
	<string>$BUNDLE_VERSION</string>
	<key>CFBundleShortVersionString</key>
	<string>$VERSION</string>
	<key>LSApplicationCategoryType</key>
	<string>public.app-category.productivity</string>
	<key>LSMinimumSystemVersion</key>
	<string>$MIN_SYSTEM_VERSION</string>
	<key>NSHighResolutionCapable</key>
	<true/>
	<key>NSAppleEventsUsageDescription</key>
	<string>ファイル &gt; 印刷… で、プレビューの印刷のダイアログを開くために使います。 / Used to open Preview's print dialog for File &gt; Print.</string>
EOF
# The document types (CFBundleDocumentTypes: Finder's Open With and the Dock) and the types the app owns come from the one list of what the app opens
# (ibis_formats::Kind::OPENABLE_EXTENSIONS, crates/ibis-formats/src/document_types.rs), not from a list typed here: a new openable extension is declared by being in the list.
# (Run with the environment of the build above, so that it reuses what that build made: the distribution's own target directory and flags, the everyday build's plain one.)
if [[ -n $QUICK ]]; then
  cargo run --release --locked -q -p ibis-formats --bin ibis-document-types -- macos >> "$APP/Contents/Info.plist"
elif [[ "$PROFILE" == release ]]; then
  RUSTFLAGS="$REMAP" CFLAGS="$C_REMAP" CXXFLAGS="$C_REMAP" ASMFLAGS="$C_REMAP" CARGO_TARGET_DIR=target/dist CARGO_PROFILE_RELEASE_DEBUG=line-tables-only CARGO_PROFILE_RELEASE_SPLIT_DEBUGINFO=packed cargo run --release --locked -q -p ibis-formats --bin ibis-document-types -- macos >> "$APP/Contents/Info.plist"
else
  cargo run --locked -q -p ibis-formats --bin ibis-document-types -- macos >> "$APP/Contents/Info.plist"
fi
printf '</dict>\n</plist>\n' >> "$APP/Contents/Info.plist"

# K0176: the Quick Look preview and thumbnail extensions (Contents/PlugIns, ids jp.ne.ibis.office.quicklook and jp.ne.ibis.office.quicklook.thumbnail, the app's version): the one script that puts them in is
# also the test copy's (scripts/build-macos-quicklook.sh). The distribution's library is built like its executable (its own target directory, the paths of this machine remapped).
if [[ "$PROFILE" == release && -x scripts/macos-quicklook-appex.sh && -d apps/macos/quicklook ]]; then
  if [[ -n $QUICK ]]; then
    scripts/macos-quicklook-appex.sh "$APP" jp.ne.ibis.office
  else
    RUSTFLAGS="$REMAP" CFLAGS="$C_REMAP" CXXFLAGS="$C_REMAP" ASMFLAGS="$C_REMAP" CARGO_TARGET_DIR=target/dist scripts/macos-quicklook-appex.sh "$APP" jp.ne.ibis.office
  fi
fi

if [[ -n $MAS ]]; then
  python3 scripts/set-apple-export-compliance.py "$APP/Contents/Info.plist"
  ENTITLEMENTS_FILE="crates/ibis-office-app/macos/mas.entitlements"
  TEMP_ENTITLEMENTS=""
  if [[ -n "${MAS_PROVISIONING_PROFILE:-}" ]]; then
    cp "$MAS_PROVISIONING_PROFILE" "$APP/Contents/embedded.provisionprofile"
    TEMP_ENTITLEMENTS=$(mktemp "${TMPDIR:-/tmp}/mas-entitlements.XXXXXX.plist")
    security cms -D -i "$MAS_PROVISIONING_PROFILE" | python3 -c '
import plistlib, sys
profile = plistlib.loads(sys.stdin.buffer.read())
prof_ent = profile.get("Entitlements", {})
with open(sys.argv[1], "rb") as f:
    ent = plistlib.load(f)
for key in ("com.apple.application-identifier", "com.apple.developer.team-identifier"):
    if key in prof_ent:
        ent[key] = prof_ent[key]
domain = "webcredentials:docs.sorane.dev"
domains = prof_ent.get("com.apple.developer.associated-domains", [])
if prof_ent.get("com.apple.application-identifier") == "B9XQU4JP48.dev.sorane.docs" and (
    "*" in domains or domain in domains
):
    ent["com.apple.developer.associated-domains"] = [domain]
else:
    print("The provisioning profile does not authorize Docs Passkey PRF.", file=sys.stderr)
with open(sys.argv[2], "wb") as f:
    plistlib.dump(ent, f)
' "$ENTITLEMENTS_FILE" "$TEMP_ENTITLEMENTS"
    ENTITLEMENTS_FILE="$TEMP_ENTITLEMENTS"
  fi
  SIGN_ID="${MAS_APP_SIGN_IDENTITY:--}"
  SIGN_OPTS=(--force --sign "$SIGN_ID" --entitlements "$ENTITLEMENTS_FILE")
  if [[ "$SIGN_ID" != "-" ]]; then
    SIGN_OPTS+=(--options runtime --timestamp)
  fi
  codesign "${SIGN_OPTS[@]}" "$APP"
  if [[ -n "$TEMP_ENTITLEMENTS" ]]; then
    rm -f "$TEMP_ENTITLEMENTS"
  fi
  if [[ -n "${MAS_INSTALLER_SIGN_IDENTITY:-}" ]]; then
    PKG="target/$PROFILE/Docs-mas.pkg"
    rm -f "$PKG"
    productbuild --component "$APP" /Applications --sign "$MAS_INSTALLER_SIGN_IDENTITY" "$PKG"
    echo "Built signed Mac App Store package: $PKG"
  fi
else
  # Ad-hoc signature so Apple Silicon runs the copied executables (the updater is
  # signed on its own first, then the app seals it).
  codesign --force --sign - "$APP/Contents/MacOS/ibisOfficeUpdater"
  codesign --force --sign - "$APP"
fi

# Tell Finder and the Dock the app changed, so they show the current icon
# instead of a cached (or blank) one after a rebuild in the same place.
touch "$APP"
# GitHub #357: what is distributed (the .app and the .dSYMs kept for the release) has none of this machine's paths or names in it: the build fails if it has.
if [[ "$PROFILE" == release && -z $QUICK ]]; then
  DSYMS=("$DSYM_DIR/ibisOffice.dSYM")
  if [[ -z $MAS ]]; then
    DSYMS+=("$DSYM_DIR/ibisOfficeUpdater.dSYM")
  fi
  bash scripts/check-symbol-paths.sh "$APP" "${DSYMS[@]}"
fi
/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister -f "$APP" || true

echo "Built $APP. Open it from Finder or with: open $APP"
