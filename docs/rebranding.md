# Fork Branding & Rebranding Guide

This repository centralizes product branding in [`brand.json`](../brand.json) at the repository root so forks (such as `soraneDocs`) can rebrand menus, dialogs, Web/PWA metadata, mobile manifests, lockups, and app icons from a single place.

## 1. Edit `brand.json`

Update [`brand.json`](../brand.json) with your fork's identity:

- `productName` / `shortName`: Full and short application name shown in menus (`About <productName>`, `Hide <productName>`, `Quit <productName>`), window titles, PWA manifest, iOS `Info.plist`, and Android `AndroidManifest.xml`.
- `wordmarkPrefix` / `wordmarkAccent`: Split wordmark rendered in the start panel, About dialog, and SVG lockups.
- `userAgent`: HTTP `User-Agent` string used by desktop network requests.
- `bundleId`: macOS `CFBundleIdentifier`.
- `primaryColor`: Primary brand color (also used for the Android adaptive icon background).
- `iconSvg`: Path to the `1024×1024` master SVG icon.
- `upstreamPoweredBy` / `upstreamProjectUrl`: Upstream attribution shown on the About screen in accordance with `NOTICE` (AGPL-3.0 section 7(b)).

## 2. How Rust & i18n consume `brand.json`

- [`crates/ibis-office-base/build.rs`](../crates/ibis-office-base/build.rs) reads `brand.json` at compile time and exposes constants via `ibis_office_base::brand::*`.
- UI localization tables under `crates/ibis-office-base/i18n/{ja,en}/*.tsv` use the `{brand}` placeholder, which `i18n::text` and `i18n::lookup_words` expand to `brand::PRODUCT_NAME`.

## 3. Sync static files & regenerate icons

Run [`scripts/sync-brand.py`](../scripts/sync-brand.py):

```bash
# Update Web, HTML, manifest, iOS/Android manifests, and SVG lockups
python3 scripts/sync-brand.py

# Also regenerate all PNG, ICO, ICNS, and Android mipmap icons from iconSvg
python3 scripts/sync-brand.py --icons

# Verify in CI that no text/manifest files have drifted from brand.json
python3 scripts/sync-brand.py --check
```

`--icons` requires `rsvg-convert` (`librsvg2-bin` on Ubuntu/Debian or `librsvg` on macOS) and Python `Pillow`. On Linux, `png2icns` (`icnsutils`) is used to build `AppIcon.icns`; on macOS, `scripts/gen-macos-icon.sh` (`sips` + `iconutil`) is used.
