#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-only
# Copyright (c) ibis inc.
# Additional terms under AGPL-3.0 section 7(b): see NOTICE.
# Build the browser version into www/.
#
#   scripts/build-web.sh            debug build
#   scripts/build-web.sh --release  release build (with wasm-opt, which must be there; NO_WASM_OPT=1 for a test build)
#   IBIS_WEB_BOM_DIR=path scripts/build-web.sh --release  also save the built pkg/ and its BOMs
#
# Needs: rustup, wasm-bindgen-cli whose version matches the wasm-bindgen crate
# in Cargo.lock, and `npm ci` for tsc. The Rust toolchain is chosen here: the
# wasm_thread crate (threads in Web Workers) uses #![feature], so the browser
# version builds with a pinned nightly (installed with the wasm32 target when
# missing); RUSTUP_TOOLCHAIN set by the caller wins.
set -euo pipefail
cd "$(dirname "$0")/.."
# The distribution keeps the release defaults (no incremental, default LTO); Cargo.toml's release profile is for development.
source scripts/dist-profile.sh
# Preserve wasm-bindgen custom sections during rustc/wasm-ld; wasm-opt handles stripping later (GitHub #357).
unset CARGO_PROFILE_RELEASE_STRIP

WEB_TOOLCHAIN=nightly-2026-09-17
export RUSTUP_TOOLCHAIN="${RUSTUP_TOOLCHAIN:-$WEB_TOOLCHAIN}"
if ! rustup run "$RUSTUP_TOOLCHAIN" rustc --version >/dev/null 2>&1; then
  rustup toolchain install "$RUSTUP_TOOLCHAIN" --profile minimal --target wasm32-unknown-unknown
elif ! rustup target list --installed --toolchain "$RUSTUP_TOOLCHAIN" | grep -qx wasm32-unknown-unknown; then
  rustup target add wasm32-unknown-unknown --toolchain "$RUSTUP_TOOLCHAIN"
fi

# The browser version runs in a host's page under a strict Content-Security-Policy and shares its origin: no coupling to a host, no HTML built
# from a string, no eval (scripts/check-web-sources.py; a line with a reason carries `host-lint-allow: <reason>`).
if [[ -f scripts/check-web-sources.py ]]; then
  python3 scripts/check-web-sources.py --self-test
  python3 scripts/check-web-sources.py
fi
if [[ -f scripts/check-gpui-hazards.py ]]; then
  python3 scripts/check-gpui-hazards.py --self-test
  python3 scripts/check-gpui-hazards.py
fi

PROFILE=debug
FLAGS=()
FEATURES=()
TARGET=target/dist
PKG=www/pkg
for arg in "$@"; do
  case "$arg" in
    --release)
      PROFILE=release
      FLAGS=(--release)
      export CARGO_PROFILE_RELEASE_OPT_LEVEL=3 CARGO_PROFILE_RELEASE_LTO=thin CARGO_PROFILE_RELEASE_PANIC=abort
      ;;
    # For the browser tests (scripts/test-web-browser.mjs): adds `window.ibisOfficeRunCommand`. Never for a distributed build: the wasm goes to target/web-test-pkg
    # (its own cargo target directory too) and the page to target/web-test/, never into www/pkg or target/dist.
    --test-hooks) FEATURES=(--features web-test); TARGET=target/web-test-cargo; PKG=target/web-test-pkg ;;
  esac
done

# Capture the source before generated notices and assets are written to www/.
if [[ -n "${IBIS_WEB_BOM_DIR:-}" ]]; then
  mkdir -- "$IBIS_WEB_BOM_DIR"
  web_source_sha=$(git rev-parse HEAD)
  EXPECTED_SOURCE_SHA="$web_source_sha" python3 scripts/desktop-ci-info.py source "$IBIS_WEB_BOM_DIR" wasm
fi

# Generate the public demo from the same pinned corpus used in compatibility CI.
mkdir -p www/samples/mermaid
MERMAID_CORPUS_DEMO="$PWD/www/samples/mermaid" cargo test --locked -p ibis-formats --test mermaid_corpus

if [[ "$PROFILE" == debug ]]; then
  # Unoptimized (opt-level=0) debug Wasm exceeds WebAssembly's 1,000,000-function
  # validator cap enforced by wasm-bindgen/walrus. Optimize for size without LTO
  # or DWARF debuginfo to stay well below the cap while keeping debug builds
  # fast and preserving target/dist/wasm32-unknown-unknown/debug/.
  export CARGO_PROFILE_DEV_OPT_LEVEL="${CARGO_PROFILE_DEV_OPT_LEVEL:-s}"
  export CARGO_PROFILE_DEV_DEBUG="${CARGO_PROFILE_DEV_DEBUG:-0}"
  export CARGO_PROFILE_DEV_PANIC="${CARGO_PROFILE_DEV_PANIC:-abort}"
  export CARGO_PROFILE_DEV_LTO="${CARGO_PROFILE_DEV_LTO:-false}"
fi
# wasm-opt: the PATH's, or the one kept in work/tools. NO_WASM_OPT=1 leaves it out on purpose (a build for a test, not one to give out).
command -v wasm-opt >/dev/null || PATH="$PATH:$(pwd)/work/tools/binaryen/bin"
if [[ "$PROFILE" == release && "${NO_WASM_OPT:-0}" != 1 ]] && ! command -v wasm-opt >/dev/null; then
  echo "wasm-opt (binaryen) is not installed: the wasm would be about 45 MB larger, too large for npm's jsDelivr. Install it, or set NO_WASM_OPT=1 for a build that is not given out." >&2
  exit 1
fi

# A deep UI tree needs more than wasm-ld's default 1 MiB stack in debug builds
# (gpui-component's own web gallery does the same).
# The paths of this machine are not to go into the wasm (see bundle-macos.sh):
# rewritten, in a target directory of its own.
REPO=$(pwd); HOMEDIR=$HOME
if command -v cygpath >/dev/null; then REPO=$(cygpath -m "$REPO"); HOMEDIR=$(cygpath -m "$HOMEDIR"); fi
REMAP="--remap-path-prefix=$HOMEDIR/.cargo/registry/src=crates.io --remap-path-prefix=$HOMEDIR/.cargo/git/checkouts=git --remap-path-prefix=$HOMEDIR/.rustup=rustup --remap-path-prefix=$REPO=."
export IBIS_THIRD_PARTY_NOTICES="$PWD/target/third-party-web.md"
python3 scripts/gen-web-licenses.py web
RUSTFLAGS="$REMAP" CARGO_TARGET_DIR="$TARGET" cargo rustc --locked -p ibis-office-app --lib --crate-type cdylib --target wasm32-unknown-unknown ${FLAGS[@]+"${FLAGS[@]}"} ${FEATURES[@]+"${FEATURES[@]}"} -- \
  -C link-arg=-zstack-size=8388608

if [[ "$PKG" == www/pkg ]]; then cp "$IBIS_THIRD_PARTY_NOTICES" www/license.md; fi

WASM="$TARGET/wasm32-unknown-unknown/$PROFILE/ibis_office_app.wasm"
wasm-bindgen "$WASM" --out-dir "$PKG" --target web
RUSTFLAGS="$REMAP" CARGO_TARGET_DIR="$TARGET" cargo build --locked -p ibis-heic-web --lib \
  --target wasm32-unknown-unknown ${FLAGS[@]+"${FLAGS[@]}"}
wasm-bindgen "$TARGET/wasm32-unknown-unknown/$PROFILE/ibis_heic_web.wasm" \
  --out-dir "$PKG/heic" --target web
RUSTFLAGS="$REMAP" CARGO_TARGET_DIR="$TARGET" cargo build --locked -p ibis-ocr-web --lib \
  --target wasm32-unknown-unknown ${FLAGS[@]+"${FLAGS[@]}"}
# Strip symbol names so the OCR worker fits the static asset limit in debug builds too.
wasm-bindgen "$TARGET/wasm32-unknown-unknown/$PROFILE/ibis_ocr_web.wasm" \
  --out-dir "$PKG/ocr" --target web --remove-name-section
RUSTFLAGS="$REMAP" CARGO_TARGET_DIR="$TARGET" cargo build --locked -p ibis-codec-web --lib \
  --target wasm32-unknown-unknown ${FLAGS[@]+"${FLAGS[@]}"}
wasm-bindgen "$TARGET/wasm32-unknown-unknown/$PROFILE/ibis_codec_web.wasm" \
  --out-dir "$PKG/codec" --target web
RUSTFLAGS="$REMAP" CARGO_TARGET_DIR="$TARGET" cargo build --locked -p ibis-c2pa-web --lib \
  --target wasm32-unknown-unknown ${FLAGS[@]+"${FLAGS[@]}"}
wasm-bindgen "$TARGET/wasm32-unknown-unknown/$PROFILE/ibis_c2pa_web.wasm" \
  --out-dir "$PKG/c2pa" --target web
RUSTFLAGS="$REMAP" CARGO_TARGET_DIR="$TARGET" cargo build --locked -p ibis-asr-web --lib \
  --target wasm32-unknown-unknown ${FLAGS[@]+"${FLAGS[@]}"}
# Strip symbol names so the ASR worker fits the static asset limit in debug builds too.
wasm-bindgen "$TARGET/wasm32-unknown-unknown/$PROFILE/ibis_asr_web.wasm" \
  --out-dir "$PKG/asr" --target web --remove-name-section
RUSTFLAGS="$REMAP" CARGO_TARGET_DIR="$TARGET" cargo build --locked -p ibis-spelling-web --lib \
  --target wasm32-unknown-unknown ${FLAGS[@]+"${FLAGS[@]}"}
wasm-bindgen "$TARGET/wasm32-unknown-unknown/$PROFILE/ibis_spelling_web.wasm" \
  --out-dir "$PKG/spelling" --target web
RUSTFLAGS="$REMAP" CARGO_TARGET_DIR="$TARGET" cargo build --locked -p ibis-vba-web --lib \
  --target wasm32-unknown-unknown ${FLAGS[@]+"${FLAGS[@]}"}
wasm-bindgen "$TARGET/wasm32-unknown-unknown/$PROFILE/ibis_vba_web.wasm" \
  --out-dir "$PKG/vba" --target web

# -O2, not -Oz (tasks/doc/reports/2026-12-05-wasm-opt-speed.md): the gzip parts are within 1 % of -Oz's (29.7 MB against 29.5 MB, 32.8 MB without wasm-opt), the app runs
# no slower in that measure, and wasm-opt takes 118 s where -Oz takes 613 s (-O3 723 s).
if [[ "$PROFILE" == release && "${NO_WASM_OPT:-0}" != 1 ]]; then
  wasm-opt -O2 --enable-bulk-memory --enable-nontrapping-float-to-int \
    "$PKG/ibis_office_app_bg.wasm" -o "$PKG/ibis_office_app_bg.wasm"
  wasm-opt -O2 --enable-bulk-memory --enable-nontrapping-float-to-int \
    "$PKG/ocr/ibis_ocr_web_bg.wasm" -o "$PKG/ocr/ibis_ocr_web_bg.wasm"
  wasm-opt -O2 --enable-bulk-memory --enable-nontrapping-float-to-int \
    "$PKG/codec/ibis_codec_web_bg.wasm" -o "$PKG/codec/ibis_codec_web_bg.wasm"
  wasm-opt -O2 --enable-bulk-memory --enable-nontrapping-float-to-int \
    "$PKG/c2pa/ibis_c2pa_web_bg.wasm" -o "$PKG/c2pa/ibis_c2pa_web_bg.wasm"
  wasm-opt -O2 --enable-bulk-memory --enable-nontrapping-float-to-int \
    "$PKG/asr/ibis_asr_web_bg.wasm" -o "$PKG/asr/ibis_asr_web_bg.wasm"
  wasm-opt -O2 --enable-bulk-memory --enable-nontrapping-float-to-int \
    "$PKG/spelling/ibis_spelling_web_bg.wasm" -o "$PKG/spelling/ibis_spelling_web_bg.wasm"
  wasm-opt -O2 --enable-bulk-memory --enable-nontrapping-float-to-int \
    "$PKG/vba/ibis_vba_web_bg.wasm" -o "$PKG/vba/ibis_vba_web_bg.wasm"
fi

# Split the optimized module for static hosts with per-file limits.
if [[ "$PROFILE" == release ]]; then
  python3 scripts/split-web-wasm.py "$PKG/ibis_office_app_bg.wasm"
else
  python3 scripts/split-web-wasm.py "$PKG/ibis_office_app_bg.wasm" --chunks-only
fi

# The tables of the languages the program does not hold (it holds English's and Japanese's only: ibis-office-base's i18n.rs, `other_files!`), one file a language, fetched by
# the page when the language is shown (www/language.ts): the files of the language's folder one after the other.
rm -rf www/i18n && mkdir -p www/i18n
for dir in crates/ibis-office-base/i18n/*/; do
  code=$(basename "$dir")
  [[ $code == en || $code == ja ]] && continue
  awk 1 "$dir"*.tsv > "www/i18n/$code.tsv"
done

# main.ts imports the typings wasm-bindgen just wrote (a test build has them in its own directory: the typings of the last normal build in www/pkg are used).
if [[ "$PKG" != www/pkg && ! -f www/pkg/ibis_office_app.d.ts ]]; then
  echo "Build www/ without --test-hooks first (tsc needs www/pkg's typings)." >&2
  exit 1
fi
if [[ ! -x node_modules/.bin/tsc ]]; then
  echo "TypeScript is not installed; run: npm ci" >&2
  exit 1
fi
# The version of this build, for the loader to check a loader-manifest.json against (the parts of the wasm are of one build: scripts/web-loader-setup.mjs).
printf "export const APP_VERSION = '%s';\n" "$(awk -F'\t' '$1 == "wasm" { sub(/\r$/, "", $2); print $2 }' crates/build-version.txt)" > www/build-info.ts
node_modules/.bin/tsc -p www
npm run build:mdbx
# tsc keeps the copyright header of ibisoffice-host.ts in the .js but drops it from the .d.ts: the same header (the first three lines of the
# source) goes on the .d.ts, as it ships in the Web archive.
{ head -n 3 www/ibisoffice-host.ts; echo; grep -v '^// \(SPDX-License-Identifier\|Copyright (c)\|Additional terms\)' www/ibisoffice-host.d.ts; } > www/ibisoffice-host.d.ts.new
mv www/ibisoffice-host.d.ts.new www/ibisoffice-host.d.ts
# The loader and the host bridge's own tests (node; the same TypeScript).
node_modules/.bin/tsc -p www/tsconfig.test.json
node --test target/www-test/test/*.test.js www/test/copy_text.test.mjs

# The same checks on what was built (wasm-bindgen's JavaScript shows what the Rust calls: a `new Function` there would need `unsafe-eval`).
if [[ -f scripts/check-web-sources.py ]]; then
  python3 scripts/check-web-sources.py --dist
fi

# Icons are fetched on demand from /assets/icons/*.svg.
ASSETS_DIR=$(cargo metadata --locked --filter-platform wasm32-unknown-unknown --format-version 1 | python3 -c '
import json, os, sys
meta = json.load(sys.stdin)
pkg = next(p for p in meta["packages"] if p["name"] == "gpui-kit-assets")
print(os.path.join(os.path.dirname(pkg["manifest_path"]), "assets"))')
mkdir -p www/assets
rm -rf www/assets/icons
cp -R "$ASSETS_DIR/icons" www/assets/icons

# The art page borders' pictures, ECMA-376's PNG files taken out of the zip
# unmodified (fetched one by one when a document uses them), with the notice.
rm -rf www/assets/artborders
mkdir -p www/assets/artborders
unzip -q -o crates/ibis-formats/data/artborders/OfficeOpenXML-WordprocessingMLArtBorders.zip -d www/assets/artborders
cp crates/ibis-formats/data/artborders/ECMA-NOTICE.txt www/assets/artborders/

if [[ "$PKG" != www/pkg ]]; then
  # The test page: a copy of www/ with the test build's wasm. www/pkg is not touched.
  rm -rf target/web-test
  cp -R www target/web-test
  rm -rf target/web-test/pkg
  cp -R "$PKG" target/web-test/pkg
  echo "Built target/web-test/ ($PROFILE, with the test hooks; not for distribution). Serve it: node scripts/serve-web.mjs target/web-test"
  exit 0
fi
# Optional static SIL OFL font chunks (`tools/ibis-font-subsetter` + `loader-manifest.json`).
# Set IBIS_WEB_FONT_SUBSETS=1 to download missing fonts listed in docs/font-list.txt;
# otherwise cached fonts in data/fonts/ are built automatically when present.
if [[ "${IBIS_WEB_FONT_SUBSETS:-}" == "1" ]]; then
  node scripts/build-web-font-subsets.mjs --out www
elif [[ "${IBIS_WEB_FONT_SUBSETS:-}" != "0" ]]; then
  node scripts/build-web-font-subsets.mjs --out www --if-cached
fi

# Versioned service worker: hashed wasm/fonts plus the app shell, one cache per build.
node scripts/build-mesh-preview.mjs
RUSTFLAGS="$REMAP" CARGO_TARGET_DIR=target/dist cargo build --locked -p ibis-wgpu-viewport --lib \
  --target wasm32-unknown-unknown --release
wasm-bindgen target/dist/wasm32-unknown-unknown/release/ibis_wgpu_viewport.wasm \
  --out-dir www/pkg/mesh-viewport --target web
node scripts/build-pwa-sw.mjs

if [[ "$PROFILE" == release && "${NO_WASM_OPT:-0}" != 1 ]]; then
  python3 scripts/check-web-assets.py www
fi

if [[ -n "${IBIS_WEB_BOM_DIR:-}" ]]; then
  test "$(git rev-parse HEAD)" = "$web_source_sha"
  python3 -m zipfile -c "$IBIS_WEB_BOM_DIR/wasm-ci.zip" www/pkg
  python3 scripts/build-bom.py wasm "$IBIS_WEB_BOM_DIR/wasm-ci.zip" "$IBIS_WEB_BOM_DIR"
  python3 scripts/desktop-ci-info.py artifacts "$IBIS_WEB_BOM_DIR"
fi

echo "Built www/ ($PROFILE). Serve it, e.g.: python3 -m http.server -d www --bind 127.0.0.1 8080, or node scripts/serve-web.mjs www (--lan for a phone on the network)"
