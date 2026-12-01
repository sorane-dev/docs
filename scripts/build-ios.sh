#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-only
# Build the iOS app bundle (IbisOffice.app) for simulator or device.
#
#   scripts/build-ios.sh            debug build for iOS simulator (aarch64-apple-ios-sim)
#   scripts/build-ios.sh --release  release build for iOS simulator
#   scripts/build-ios.sh --device   release build for physical iOS device (aarch64-apple-ios)
set -euo pipefail
cd "$(dirname "$0")/.."

TARGET=aarch64-apple-ios-sim
SDK=iphonesimulator
PROFILE=debug
CARGO_FLAGS=()
MIN_VERSION_FLAG="-mios-simulator-version-min=16.0"
IPA=""

for arg in "$@"; do
  case "$arg" in
    --release)
      PROFILE=release
      CARGO_FLAGS=(--release)
      ;;
    --device)
      TARGET=aarch64-apple-ios
      SDK=iphoneos
      PROFILE=release
      CARGO_FLAGS=(--release)
      MIN_VERSION_FLAG="-miphoneos-version-min=16.0"
      ;;
    --ipa)
      IPA=1
      ;;
  esac
done

echo "1. Building libibis_office_app.a ($TARGET, $PROFILE)..."
export IBIS_THIRD_PARTY_NOTICES="$PWD/target/third-party-ios.md"
IBIS_IOS_TARGET="$TARGET" python3 scripts/gen-web-licenses.py ios
IOS_RUSTFLAGS="${RUSTFLAGS:-}"
IOS_LINK_FLAGS=()
if [[ "$PROFILE" == "release" ]]; then
  source scripts/dist-profile.sh
  # Strip the final linked Mach-O executable after clang links the staticlib rather than stripping objects inside .a.
  export CARGO_PROFILE_RELEASE_STRIP=none
  REMAP="--remap-path-prefix=$HOME/.cargo/registry/src=crates.io --remap-path-prefix=$HOME/.cargo/git/checkouts=git --remap-path-prefix=$HOME/.rustup=rustup --remap-path-prefix=$(pwd)=."
  IOS_RUSTFLAGS="${IOS_RUSTFLAGS:+$IOS_RUSTFLAGS }$REMAP"
  IOS_LINK_FLAGS+=(-Wl,-dead_strip)
fi
RUSTFLAGS="$IOS_RUSTFLAGS" IPHONEOS_DEPLOYMENT_TARGET=16.0 cargo rustc --locked -p ibis-office-app --no-default-features --lib --crate-type staticlib --target "$TARGET" ${CARGO_FLAGS[@]+"${CARGO_FLAGS[@]}"}

LIB_PATH="target/$TARGET/$PROFILE/libibis_office_app.a"
APP_DIR="target/ios-app/IbisOffice.app"
rm -rf "$APP_DIR"
mkdir -p "$APP_DIR"

SDK_PATH=$(xcrun --sdk "$SDK" --show-sdk-path)

echo "2. Compiling Objective-C UIKit host and linking IbisOffice.app..."
clang -fobjc-arc -arch arm64 -isysroot "$SDK_PATH" "$MIN_VERSION_FLAG" \
  ${IOS_LINK_FLAGS[@]+"${IOS_LINK_FLAGS[@]}"} \
  apps/ios/main.m "$LIB_PATH" \
  -framework UIKit \
  -framework Foundation \
  -framework Metal \
  -framework QuartzCore \
  -framework CoreGraphics \
  -framework CoreText \
  -framework CoreNFC \
  -framework UniformTypeIdentifiers \
  -framework Security \
  -framework SystemConfiguration \
  -lc++ -lz -liconv \
  -o "$APP_DIR/IbisOffice"

if [[ "$PROFILE" == "release" ]]; then
  # Remove local/non-exported symbol tables from the Mach-O binary before codesign.
  strip "$APP_DIR/IbisOffice"
fi

cp apps/ios/Info.plist "$APP_DIR/Info.plist"
IOS_VERSION=$(awk -F '\t' '$1=="iOS"{print $2}' version.txt 2>/dev/null || true)
if [[ -n "$IOS_VERSION" ]]; then
  /usr/libexec/PlistBuddy -c "Set :CFBundleShortVersionString $IOS_VERSION" "$APP_DIR/Info.plist"
fi
if [[ -n "${IOS_BUNDLE_VERSION:-}" ]]; then
  /usr/libexec/PlistBuddy -c "Set :CFBundleVersion $IOS_BUNDLE_VERSION" "$APP_DIR/Info.plist"
fi
PARTIAL_PLIST=$(mktemp)
xcrun actool apps/ios/Assets.xcassets \
  --compile "$APP_DIR" \
  --platform "$SDK" \
  --minimum-deployment-target 16.0 \
  --app-icon AppIcon \
  --output-partial-info-plist "$PARTIAL_PLIST" >/dev/null
/usr/libexec/PlistBuddy -c "Merge $PARTIAL_PLIST" "$APP_DIR/Info.plist"
rm -f "$PARTIAL_PLIST"
DEV_DIR=$(xcode-select -p)
SDK_VERSION=$(xcrun --sdk "$SDK" --show-sdk-version)
SDK_BUILD=$(xcrun --sdk "$SDK" --show-sdk-build-version)
SDK_CANONICAL=$(plutil -extract CanonicalName raw "$SDK_PATH/SDKSettings.plist" 2>/dev/null || echo "${SDK}${SDK_VERSION}")
DT_XCODE=$(plutil -extract DTXcode raw "$DEV_DIR/../Info.plist" 2>/dev/null || true)
DT_XCODE_BUILD=$(plutil -extract ProductBuildVersion raw "$DEV_DIR/../version.plist" 2>/dev/null || true)
SUPPORTED_PLATFORM="iPhoneOS"
if [[ "$SDK" == "iphonesimulator" ]]; then
  SUPPORTED_PLATFORM="iPhoneSimulator"
fi
python3 -c '
import plistlib, sys
path, sdk, ver, build, canonical, xcode, xcode_build, platform = sys.argv[1:]
with open(path, "rb") as f:
    plist = plistlib.load(f)
plist["DTPlatformName"] = sdk
plist["DTPlatformVersion"] = ver
plist["DTPlatformBuild"] = build
plist["DTSDKName"] = canonical
plist["DTSDKBuild"] = build
plist["CFBundleSupportedPlatforms"] = [platform]
if xcode:
    plist["DTXcode"] = xcode
if xcode_build:
    plist["DTXcodeBuild"] = xcode_build
with open(path, "wb") as f:
    plistlib.dump(plist, f)
' "$APP_DIR/Info.plist" "$SDK" "$SDK_VERSION" "$SDK_BUILD" "$SDK_CANONICAL" "$DT_XCODE" "$DT_XCODE_BUILD" "$SUPPORTED_PLATFORM"
mkdir -p "$APP_DIR/Licenses"
cp "$IBIS_THIRD_PARTY_NOTICES" "$APP_DIR/Licenses/third-party-licenses.md"
cp crates/ibis-office-app/fonts/OFL.txt "$APP_DIR/Licenses/IBM-Plex-OFL.txt"

if [[ -n "$IPA" ]]; then
  python3 scripts/set-apple-export-compliance.py "$APP_DIR/Info.plist"
fi

SIGN_ID="${IOS_APP_SIGN_IDENTITY:--}"
SIGN_OPTS=(--force --sign "$SIGN_ID")
TEMP_ENTITLEMENTS=""
if [[ -n "${IOS_PROVISIONING_PROFILE:-}" ]]; then
  cp "$IOS_PROVISIONING_PROFILE" "$APP_DIR/embedded.mobileprovision"
  TEMP_ENTITLEMENTS=$(mktemp "${TMPDIR:-/tmp}/ios-entitlements.XXXXXX.plist")
  security cms -D -i "$IOS_PROVISIONING_PROFILE" | python3 -c '
import plistlib, sys
profile = plistlib.loads(sys.stdin.buffer.read())
prof_ent = profile.get("Entitlements", {})
ent = {}
for key in ("application-identifier", "com.apple.developer.team-identifier"):
    if key in prof_ent:
        ent[key] = prof_ent[key]
# The UIKit bridge uses NFCTagReaderSession for ISO 7816 tags.
nfc_key = "com.apple.developer.nfc.readersession.formats"
if "TAG" in prof_ent.get(nfc_key, []):
    ent[nfc_key] = ["TAG"]
ent["get-task-allow"] = False
with open(sys.argv[1], "wb") as f:
    plistlib.dump(ent, f)
' "$TEMP_ENTITLEMENTS"
  SIGN_OPTS+=(--entitlements "$TEMP_ENTITLEMENTS")
fi
if [[ "$SIGN_ID" != "-" ]]; then
  SIGN_OPTS+=(--timestamp)
fi
codesign "${SIGN_OPTS[@]}" "$APP_DIR"
if [[ -n "$TEMP_ENTITLEMENTS" ]]; then
  rm -f "$TEMP_ENTITLEMENTS"
fi

echo "Built: $APP_DIR"

if [[ -n "$IPA" ]]; then
  PAYLOAD_DIR="target/ios-app/Payload"
  IPA_PATH="target/ios-app/IbisOffice.ipa"
  rm -rf "$PAYLOAD_DIR" "$IPA_PATH"
  mkdir -p "$PAYLOAD_DIR"
  ditto "$APP_DIR" "$PAYLOAD_DIR/IbisOffice.app"
  (cd target/ios-app && ditto -c -k --sequesterRsrc --keepParent Payload IbisOffice.ipa)
  rm -rf "$PAYLOAD_DIR"
  echo "Built IPA: $IPA_PATH"
fi
