#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-only
# Build a NativeActivity + JNI bridge APK (and optionally a Play-ready AAB) for Android (arm64-v8a).
set -euo pipefail
cd "$(dirname "$0")/.."

BUILD_MODE=preview
BUILD_AAB=0
BUILD_APK=1
REQUIRE_RELEASE_KEYSTORE=0
EMULATOR=0
ANDROID_ABI=arm64-v8a
RUST_TARGET=aarch64-linux-android

while [[ $# -gt 0 ]]; do
  case "$1" in
    --release)
      BUILD_MODE=release
      shift
      ;;
    --debug-rust)
      BUILD_MODE=debug
      shift
      ;;
    --emulator)
      EMULATOR=1
      case "${2:-}" in
        arm64-v8a) ;;
        x86_64) ANDROID_ABI=x86_64; RUST_TARGET=x86_64-linux-android ;;
        *) echo "Use --emulator arm64-v8a or --emulator x86_64" >&2; exit 2 ;;
      esac
      shift 2
      ;;
    --aab)
      BUILD_AAB=1
      shift
      ;;
    --aab-only)
      BUILD_AAB=1
      BUILD_APK=0
      shift
      ;;
    --require-release-keystore)
      REQUIRE_RELEASE_KEYSTORE=1
      shift
      ;;
    *)
      echo "Unknown option: $1" >&2
      echo "Usage: $0 [--release | --debug-rust] [--emulator arm64-v8a|x86_64] [--aab | --aab-only] [--require-release-keystore]" >&2
      exit 2
      ;;
  esac
done

if [[ "$EMULATOR" == 1 && ( "$BUILD_MODE" == release || "$BUILD_AAB" == 1 || "$REQUIRE_RELEASE_KEYSTORE" == 1 ) ]]; then
  echo "The emulator APK cannot be built as a distribution package." >&2
  exit 2
fi

if [[ -z "${ANDROID_HOME:-}" ]]; then
  if [[ -d "$HOME/Library/Android/sdk" ]]; then
    ANDROID_HOME="$HOME/Library/Android/sdk"
  elif [[ -d "/usr/local/lib/android/sdk" ]]; then
    ANDROID_HOME="/usr/local/lib/android/sdk"
  elif [[ -d "$HOME/Android/Sdk" ]]; then
    ANDROID_HOME="$HOME/Android/Sdk"
  else
    echo "ANDROID_HOME is not set and default SDK paths were not found." >&2
    exit 1
  fi
fi
export ANDROID_HOME

GRADLE_BIN="${GRADLE_BIN:-gradle}"
if ! command -v "$GRADLE_BIN" >/dev/null 2>&1; then
  echo "Gradle 9.9.3 is required (install Gradle or set GRADLE_BIN)." >&2
  exit 1
fi

BUILD_TOOLS=$(ls -d "$ANDROID_HOME/build-tools/"* | sort -V | tail -n 1)
ANDROID_COMPILE_SDK="${ANDROID_COMPILE_SDK:-36}"
if [[ -d "$ANDROID_HOME/platforms/android-${ANDROID_COMPILE_SDK}" ]]; then
  PLATFORM_DIR="$ANDROID_HOME/platforms/android-${ANDROID_COMPILE_SDK}"
else
  PLATFORM_DIR=$(ls -d "$ANDROID_HOME/platforms/android-"* | sort -V | tail -n 1)
fi
ANDROID_COMPILE_SDK="${PLATFORM_DIR##*-}"
NDK_DIR=$(ls -d "$ANDROID_HOME/ndk/"* | sort -V | tail -n 1)
STRIP=$(find "$NDK_DIR/toolchains/llvm/prebuilt" -name llvm-strip | head -n 1)
READELF=$(find "$NDK_DIR/toolchains/llvm/prebuilt" -name llvm-readelf | head -n 1)

if [[ -z "$STRIP" || ! -x "$STRIP" ]]; then
  echo "llvm-strip not found under $NDK_DIR" >&2
  exit 1
fi

ANDROID_VERSION_NAME="${ANDROID_VERSION_NAME:-$(python3 -c 'import sys; sys.path.insert(0, "scripts"); from docs_build import version_for; print(version_for("Android"))')}"
ANDROID_VERSION_CODE="${ANDROID_VERSION_CODE:-$(python3 -c 'import sys; sys.path.insert(0, "scripts"); from docs_build import build_number; n = build_number(); print(n if n else 1)')}"

if ! [[ "$ANDROID_VERSION_CODE" =~ ^[1-9][0-9]*$ ]]; then
  echo "ANDROID_VERSION_CODE must be a positive integer (got: $ANDROID_VERSION_CODE)" >&2
  exit 1
fi

PROFILE_FLAG=()
TARGET_PROFILE=debug
if [[ "$BUILD_MODE" != "debug" ]]; then
  # Use the same optimized renderer for local smoke tests and release builds.
  PROFILE_FLAG=(--release)
  TARGET_PROFILE=release
fi

echo "Building Android $ANDROID_ABI ($TARGET_PROFILE) versionName=$ANDROID_VERSION_NAME versionCode=$ANDROID_VERSION_CODE"

echo "1. Building libibis_office_app.so ($ANDROID_ABI, $TARGET_PROFILE)..."
export IBIS_THIRD_PARTY_NOTICES="$PWD/target/third-party-android.md"
IBIS_ANDROID_TARGET="$RUST_TARGET" python3 scripts/gen-web-licenses.py android
RUSTFLAGS_VAR=CARGO_TARGET_AARCH64_LINUX_ANDROID_RUSTFLAGS
if [[ "$RUST_TARGET" == x86_64-linux-android ]]; then
  RUSTFLAGS_VAR=CARGO_TARGET_X86_64_LINUX_ANDROID_RUSTFLAGS
fi
ANDROID_RUSTFLAGS="${!RUSTFLAGS_VAR:-} -C link-arg=-Wl,-z,max-page-size=16384"
if [[ "$TARGET_PROFILE" == "release" ]]; then
  export CARGO_PROFILE_RELEASE_OPT_LEVEL="${CARGO_PROFILE_RELEASE_OPT_LEVEL:-z}"
  export CARGO_PROFILE_RELEASE_LTO="${CARGO_PROFILE_RELEASE_LTO:-fat}"
  export CARGO_PROFILE_RELEASE_CODEGEN_UNITS="${CARGO_PROFILE_RELEASE_CODEGEN_UNITS:-1}"
  export CARGO_PROFILE_RELEASE_INCREMENTAL="${CARGO_PROFILE_RELEASE_INCREMENTAL:-false}"
  # Keep panic=unwind so file-read and PDF/JTD panic-isolation boundaries
  # (`catch_read_panic`, `PdfViewerState::isolated`, worker thread `.join()`)
  # surface errors cleanly instead of aborting the whole Android process.
  export CARGO_PROFILE_RELEASE_PANIC="${CARGO_PROFILE_RELEASE_PANIC:-unwind}"
  export CARGO_PROFILE_RELEASE_STRIP="${CARGO_PROFILE_RELEASE_STRIP:-symbols}"
  export IBIS_OFFICE_DIST=1
  REMAP="--remap-path-prefix=$HOME/.cargo/registry/src=crates.io --remap-path-prefix=$HOME/.cargo/git/checkouts=git --remap-path-prefix=$HOME/.rustup=rustup --remap-path-prefix=$(pwd)=."
  # The Android NDK linker can mislink split AArch64 GOT references with ICF
  # (LLVM #129122), causing native crashes in otherwise safe Rust code.
  ANDROID_RUSTFLAGS="$ANDROID_RUSTFLAGS $REMAP -C link-arg=-Wl,--gc-sections -C link-arg=-Wl,--icf=none -C link-arg=-Wl,--pack-dyn-relocs=android"
fi
export "$RUSTFLAGS_VAR=$ANDROID_RUSTFLAGS"
cargo ndk -t "$ANDROID_ABI" build --locked -p ibis-office-app --no-default-features --lib ${PROFILE_FLAG[@]+"${PROFILE_FLAG[@]}"}

SO_PATH="target/$RUST_TARGET/$TARGET_PROFILE/libibis_office_app.so"
OUT_DIR="target/android-apk"
rm -rf "$OUT_DIR"
mkdir -p "$OUT_DIR/lib/$ANDROID_ABI"

echo "2. Stripping shared library and checking 16 KB ELF alignment..."
"$STRIP" --strip-unneeded -o "$OUT_DIR/lib/$ANDROID_ABI/libibis_office_app.so" "$SO_PATH"
if [[ -n "${READELF:-}" && -x "$READELF" ]]; then
  python3 - "$READELF" "$OUT_DIR/lib/$ANDROID_ABI/libibis_office_app.so" <<'PY'
import subprocess, sys
readelf, so_path = sys.argv[1], sys.argv[2]
out = subprocess.check_output([readelf, "-lW", so_path], text=True)
aligns = []
for line in out.splitlines():
    parts = line.split()
    if parts and parts[0] == "LOAD":
        aligns.append(int(parts[-1], 16))
if not aligns:
    sys.exit(f"No PT_LOAD segments found in {so_path}")
bad = [hex(a) for a in aligns if a < 0x4000]
if bad:
    sys.exit(f"16 KB page-size alignment check failed for {so_path}: PT_LOAD aligns={bad}")
print(f"Verified 16 KB ELF alignment ({len(aligns)} PT_LOAD segments, min align={hex(min(aligns))})")
PY
fi

KEYSTORE="${ANDROID_KEYSTORE_PATH:-target/android-debug.keystore}"
KEY_ALIAS="${ANDROID_KEY_ALIAS:-androiddebugkey}"
KEYSTORE_PASS="${ANDROID_KEYSTORE_PASS:-android}"
KEY_PASS="${ANDROID_KEY_PASS:-$KEYSTORE_PASS}"

if [[ "$REQUIRE_RELEASE_KEYSTORE" == "1" ]]; then
  if [[ -z "${ANDROID_KEYSTORE_PATH:-}" || ! -f "$ANDROID_KEYSTORE_PATH" ]]; then
    echo "--require-release-keystore was set, but ANDROID_KEYSTORE_PATH is missing or does not exist." >&2
    exit 1
  fi
  if [[ -z "${ANDROID_KEY_ALIAS:-}" || -z "${ANDROID_KEYSTORE_PASS:-}" ]]; then
    echo "--require-release-keystore requires ANDROID_KEY_ALIAS and ANDROID_KEYSTORE_PASS." >&2
    exit 1
  fi
else
  if [[ ! -f "$KEYSTORE" ]]; then
    keytool -genkeypair -v -keystore "$KEYSTORE" \
      -alias "$KEY_ALIAS" \
      -storepass "$KEYSTORE_PASS" \
      -keypass "$KEY_PASS" \
      -keyalg RSA -keysize 2048 -validity 10000 \
      -dname "CN=Android Debug,O=Android,C=US" >/dev/null 2>&1
  fi
fi

echo "3. Packaging Android app with Gradle..."
mkdir -p "$OUT_DIR/assets/licenses"
cp "$IBIS_THIRD_PARTY_NOTICES" "$OUT_DIR/assets/licenses/third-party-licenses.md"
cp crates/ibis-office-app/fonts/OFL.txt "$OUT_DIR/assets/licenses/IBM-Plex-OFL.txt"
GRADLE_TASKS=()
if [[ "$BUILD_APK" == "1" ]]; then
  GRADLE_TASKS+=(assembleRelease)
fi
GRADLE_EMULATOR=()
if [[ "$EMULATOR" == 1 ]]; then
  # The debug variant permits adb run-as to stage sample documents in the app sandbox.
  GRADLE_TASKS=(assembleDebug)
  GRADLE_EMULATOR=(-PpreviewAbi="$ANDROID_ABI")
fi
if [[ "$BUILD_AAB" == "1" ]]; then
  GRADLE_TASKS+=(bundleRelease)
fi
"$GRADLE_BIN" -p apps/android --no-daemon --stacktrace \
  -PcompileSdk="$ANDROID_COMPILE_SDK" \
  -PappVersionCode="$ANDROID_VERSION_CODE" \
  -PappVersionName="$ANDROID_VERSION_NAME" \
  ${GRADLE_EMULATOR[@]+"${GRADLE_EMULATOR[@]}"} "${GRADLE_TASKS[@]}"
if [[ "$EMULATOR" == 1 ]]; then
  APK="$OUT_DIR/gradle/outputs/apk/debug/sorane-docs-android-debug.apk"
  "$BUILD_TOOLS/apksigner" verify "$APK"
  cp "$APK" "$OUT_DIR/ibis-office-emulator.apk"
  echo "Built: $OUT_DIR/ibis-office-emulator.apk"
  exit 0
fi
if [[ "$BUILD_APK" == "1" ]]; then
  UNSIGNED_APK="$OUT_DIR/gradle/outputs/apk/release/sorane-docs-android-release-unsigned.apk"
  "$BUILD_TOOLS/zipalign" -c -P 16 4 "$UNSIGNED_APK"

  APK_NAME="ibis-office-debug.apk"
  if [[ "$BUILD_MODE" == "release" ]]; then
    APK_NAME="ibis-office-android-arm64.apk"
  fi

  "$BUILD_TOOLS/apksigner" sign \
    --ks "$KEYSTORE" \
    --ks-key-alias "$KEY_ALIAS" \
    --ks-pass "pass:$KEYSTORE_PASS" \
    --key-pass "pass:$KEY_PASS" \
    --out "$OUT_DIR/$APK_NAME" \
    "$UNSIGNED_APK"

  "$BUILD_TOOLS/apksigner" verify "$OUT_DIR/$APK_NAME"

  ls -lh "$OUT_DIR/$APK_NAME"
  echo "Built: $OUT_DIR/$APK_NAME"
fi

if [[ "$BUILD_AAB" == "1" ]]; then
  echo "4. Signing and verifying Android App Bundle (AAB)..."
  BUNDLETOOL_CMD=()
  if command -v bundletool >/dev/null 2>&1; then
    BUNDLETOOL_CMD=(bundletool)
  elif [[ -n "${BUNDLETOOL_JAR:-}" && -f "$BUNDLETOOL_JAR" ]]; then
    BUNDLETOOL_CMD=(java -jar "$BUNDLETOOL_JAR")
  else
    echo "bundletool not found (install bundletool or set BUNDLETOOL_JAR)." >&2
    exit 1
  fi

  AAB_NAME="ibis-office-debug.aab"
  if [[ "$BUILD_MODE" == "release" ]]; then
    AAB_NAME="ibis-office-android-arm64.aab"
  fi
  cp "$OUT_DIR/gradle/outputs/bundle/release/sorane-docs-android-release.aab" "$OUT_DIR/$AAB_NAME"

  jarsigner -digestalg SHA-256 \
    -keystore "$KEYSTORE" \
    -storepass "$KEYSTORE_PASS" \
    -keypass "$KEY_PASS" \
    "$OUT_DIR/$AAB_NAME" \
    "$KEY_ALIAS" >/dev/null

  jarsigner -verify "$OUT_DIR/$AAB_NAME" >/dev/null
  "${BUNDLETOOL_CMD[@]}" validate --bundle="$OUT_DIR/$AAB_NAME"
  manifest=$("${BUNDLETOOL_CMD[@]}" dump manifest --bundle="$OUT_DIR/$AAB_NAME")
  grep -Fq "android:versionCode=\"${ANDROID_VERSION_CODE}\"" <<< "$manifest" || {
    echo "AAB manifest did not contain expected android:versionCode=${ANDROID_VERSION_CODE}" >&2
    exit 1
  }

  ls -lh "$OUT_DIR/$AAB_NAME"
  echo "Built: $OUT_DIR/$AAB_NAME"
fi
