#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-only
# Copyright (c) ibis inc.
# Additional terms under AGPL-3.0 section 7(b): see NOTICE.
"""Sync product branding from brand.json across Web, desktop, iOS, and Android assets.

Usage:
  python3 scripts/sync-brand.py           # Sync text/SVG/manifest/plist files
  python3 scripts/sync-brand.py --icons   # Also regenerate PNG/ICO/ICNS/Android icons
  python3 scripts/sync-brand.py --check   # Verify text files are in sync (exit 1 if drifted)
"""

from __future__ import annotations

import argparse
import json
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent


def load_brand(path: Path) -> dict[str, str]:
    return json.loads(path.read_text(encoding="utf-8"))


def replace_or_fail(content: str, pattern: str, replacement: str, label: str) -> str:
    new_content, count = re.subn(pattern, replacement, content, count=1, flags=re.MULTILINE)
    if count == 0:
        raise RuntimeError(f"Pattern not found in {label}: {pattern}")
    return new_content


def extract_svg_inner(svg_text: str) -> str:
    m = re.search(r"<svg[^>]*>(.*)</svg>", svg_text, flags=re.DOTALL)
    if not m:
        raise RuntimeError("Invalid SVG: missing <svg>...</svg>")
    lines = [line.strip() for line in m.group(1).strip().splitlines() if line.strip() and not line.strip().startswith("<!--")]
    return "\n".join(f"    {line}" for line in lines)


def sync_lockup(path: Path, brand: dict[str, str], icon_inner: str, check: bool, drifted: list[str]) -> None:
    content = path.read_text(encoding="utf-8")
    updated = re.sub(
        r'(<svg x="4" y="8" width="68" height="68" viewBox="0 0 1024 1024">\n).*?(\n  </svg>)',
        rf"\g<1>{icon_inner}\g<2>",
        content,
        count=1,
        flags=re.DOTALL,
    )
    updated = re.sub(
        r'(<tspan font-weight="400">).*?(</tspan><tspan font-weight="700">).*?(</tspan>)',
        rf'\g<1>{brand["wordmarkPrefix"]}\g<2>{brand["wordmarkAccent"]}\g<3>',
        updated,
        count=1,
    )
    updated = re.sub(
        r'(<text x="87" y="67"[^>]*>\n\s*).*?(\n\s*</text>)',
        rf'\g<1>{brand["upstreamPoweredBy"]}\g<2>',
        updated,
        count=1,
    )
    apply_change(path, content, updated, check, drifted)


def apply_change(path: Path, old: str, new: str, check: bool, drifted: list[str]) -> None:
    if old == new:
        return
    rel = str(path.relative_to(ROOT))
    if check:
        drifted.append(rel)
    else:
        path.write_text(new, encoding="utf-8")
        print(f"updated {rel}")


def sync_text_files(brand: dict[str, str], check: bool) -> list[str]:
    drifted: list[str] = []
    name = brand["productName"]
    short = brand["shortName"]
    desc_ja = brand["descriptionJa"]
    tagline_ja = brand["taglineJa"]

    # 1. www/brand.ts
    p = ROOT / "www/brand.ts"
    old = p.read_text(encoding="utf-8")
    new = replace_or_fail(old, r"(Name\s*=\s*)'[^']*'", rf"\1'{name}'", "www/brand.ts")
    apply_change(p, old, new, check, drifted)

    # 2. www/manifest.webmanifest
    p = ROOT / "www/manifest.webmanifest"
    old = p.read_text(encoding="utf-8")
    data = json.loads(old)
    data["name"] = name
    data["short_name"] = short
    new = json.dumps(data, ensure_ascii=False, indent=2) + "\n"
    apply_change(p, old, new, check, drifted)

    # 3. www/index.html
    p = ROOT / "www/index.html"
    old = p.read_text(encoding="utf-8")
    new = replace_or_fail(old, r'(<meta name="description" content=")[^"]*(")', rf"\g<1>{desc_ja}\g<2>", "www/index.html")
    new = replace_or_fail(new, r"(<title>)[^<]*(</title>)", rf"\g<1>{name} — {tagline_ja}\g<2>", "www/index.html")
    new = replace_or_fail(new, r'(<span id="status-text">)[^<]*(</span>)', rf"\g<1>{name} を読み込んでいます…\g<2>", "www/index.html")
    apply_change(p, old, new, check, drifted)

    # 4. www/editor.html
    p = ROOT / "www/editor.html"
    old = p.read_text(encoding="utf-8")
    new = replace_or_fail(old, r"(<title>)[^<]*(</title>)", rf"\g<1>{name}\g<2>", "www/editor.html")
    new = replace_or_fail(new, r'(<span id="status-text">)[^<]*(</span>)', rf"\g<1>Loading {name}…\g<2>", "www/editor.html")
    apply_change(p, old, new, check, drifted)

    # 5. www/offline.html
    p = ROOT / "www/offline.html"
    old = p.read_text(encoding="utf-8")
    new = replace_or_fail(old, r"(<title>)[^<]*(</title>)", rf"\g<1>{name} — オフライン\g<2>", "www/offline.html")
    new = replace_or_fail(new, r"(<p>)[^\s<]+(\s+のアプリ本体を)", rf"\g<1>{name}\g<2>", "www/offline.html")
    apply_change(p, old, new, check, drifted)

    # 6. apps/ios/Info.plist
    p = ROOT / "apps/ios/Info.plist"
    old = p.read_text(encoding="utf-8")
    new = replace_or_fail(old, r"(<key>CFBundleName</key>\s*<string>)[^<]*(</string>)", rf"\g<1>{name}\g<2>", "apps/ios/Info.plist")
    new = replace_or_fail(new, r"(<key>CFBundleDisplayName</key>\s*<string>)[^<]*(</string>)", rf"\g<1>{name}\g<2>", "apps/ios/Info.plist")
    apply_change(p, old, new, check, drifted)

    # 7. apps/android/AndroidManifest.xml
    p = ROOT / "apps/android/AndroidManifest.xml"
    old = p.read_text(encoding="utf-8")
    new = replace_or_fail(old, r'(android:label=")[^"]*(")', rf"\g<1>{name}\g<2>", "apps/android/AndroidManifest.xml")
    apply_change(p, old, new, check, drifted)

    # 8. apps/android/res/values/ic_launcher_background.xml
    p = ROOT / "apps/android/res/values/ic_launcher_background.xml"
    if p.exists():
        old = p.read_text(encoding="utf-8")
        new = replace_or_fail(old, r'(<color name="ic_launcher_background">)[^<]*(</color>)', rf'\g<1>{brand["primaryColor"]}\g<2>', str(p.relative_to(ROOT)))
        apply_change(p, old, new, check, drifted)

    # 9. Icon SVG + Lockups
    icon_svg_path = ROOT / brand["iconSvg"]
    icon_svg_text = icon_svg_path.read_text(encoding="utf-8")
    favicon_svg = ROOT / "www/favicon.svg"
    apply_change(favicon_svg, favicon_svg.read_text(encoding="utf-8"), icon_svg_text, check, drifted)

    icon_inner = extract_svg_inner(icon_svg_text)
    for lockup in [ROOT / "asset/sorane-docs-lockup-light.svg", ROOT / "asset/sorane-docs-lockup-dark.svg"]:
        if lockup.exists():
            sync_lockup(lockup, brand, icon_inner, check, drifted)

    return drifted


def regenerate_icons(brand: dict[str, str]) -> None:
    if not shutil.which("rsvg-convert"):
        raise RuntimeError("rsvg-convert is required for --icons (install librsvg2-bin / librsvg)")
    from PIL import Image

    svg = ROOT / brand["iconSvg"]
    for size in (16, 24, 32, 48, 256, 512):
        subprocess.run(
            ["rsvg-convert", "-w", str(size), "-h", str(size), str(svg), "-o", str(ROOT / f"crates/ibis-office-app/branding/png/{size}.png")],
            check=True,
        )
    for size, out_name in ((192, "icon-192.png"), (512, "icon-512.png")):
        subprocess.run(
            ["rsvg-convert", "-w", str(size), "-h", str(size), str(svg), "-o", str(ROOT / f"www/pwa/{out_name}")],
            check=True,
        )
    macos_png = ROOT / "crates/ibis-office-app/macos/AppIcon.png"
    subprocess.run(["rsvg-convert", "-w", "1024", "-h", "1024", str(svg), "-o", str(macos_png)], check=True)

    # Multi-size ICOs
    im1024 = Image.open(macos_png)
    im1024.save(ROOT / "www/favicon.ico", format="ICO", sizes=[(16, 16), (32, 32), (48, 48)])
    im1024.save(ROOT / "crates/ibis-office-app/branding/sorane-docs.ico", format="ICO", sizes=[(16, 16), (24, 24), (32, 32), (48, 48), (256, 256)])

    # Android legacy PNGs
    for size, density in ((48, "mdpi"), (256, "xxxhdpi")):
        subprocess.run(
            ["rsvg-convert", "-w", str(size), "-h", str(size), str(svg), "-o", str(ROOT / f"apps/android/res/mipmap-{density}/ic_launcher.png")],
            check=True,
        )

    # macOS .icns if png2icns or gen-macos-icon.sh is available
    if shutil.which("png2icns"):
        with tempfile.TemporaryDirectory() as tmp:
            tmp_dir = Path(tmp)
            pngs = []
            for size in (16, 32, 128, 256, 512):
                out = tmp_dir / f"{size}.png"
                subprocess.run(["rsvg-convert", "-w", str(size), "-h", str(size), str(svg), "-o", str(out)], check=True)
                pngs.append(str(out))
            pngs.append(str(macos_png))
            subprocess.run(["png2icns", str(ROOT / "crates/ibis-office-app/macos/AppIcon.icns"), *pngs], check=True)
    elif sys.platform == "darwin":
        subprocess.run([str(ROOT / "scripts/gen-macos-icon.sh")], check=True)

    # Full-bleed opaque iOS & apple-touch-icon (strip outer rounded-rect margin)
    svg_text = svg.read_text(encoding="utf-8")
    fullbleed_svg = re.sub(
        r'<rect\b[^>]*fill="' + re.escape(brand["primaryColor"]) + r'"[^>]*/?>',
        f'<rect x="0" y="0" width="1024" height="1024" fill="{brand["primaryColor"]}"/>',
        svg_text,
        count=1,
        flags=re.IGNORECASE,
    )
    with tempfile.TemporaryDirectory() as tmp:
        tmp_dir = Path(tmp)
        fb_svg = tmp_dir / "fullbleed.svg"
        fb_svg.write_text(fullbleed_svg, encoding="utf-8")
        ios_tmp = tmp_dir / "ios.png"
        apple_tmp = tmp_dir / "apple.png"
        subprocess.run(["rsvg-convert", "-w", "1024", "-h", "1024", str(fb_svg), "-o", str(ios_tmp)], check=True)
        subprocess.run(["rsvg-convert", "-w", "180", "-h", "180", str(fb_svg), "-o", str(apple_tmp)], check=True)
        Image.open(ios_tmp).convert("RGB").save(ROOT / "apps/ios/Assets.xcassets/AppIcon.appiconset/AppIcon.png", optimize=True)
        Image.open(apple_tmp).convert("RGB").save(ROOT / "www/pwa/apple-touch-icon.png", optimize=True)

    print("Regenerated all raster/ICO/ICNS icons.")


def main() -> int:
    parser = argparse.ArgumentParser(description="Sync branding from brand.json across the repository.")
    parser.add_argument("--brand", type=Path, default=ROOT / "brand.json", help="Path to brand.json")
    parser.add_argument("--check", action="store_true", help="Check whether files are in sync with brand.json")
    parser.add_argument("--icons", action="store_true", help="Regenerate PNG/ICO/ICNS/Android icons from iconSvg")
    args = parser.parse_args()

    brand = load_brand(args.brand)
    drifted = sync_text_files(brand, check=args.check)
    if args.check:
        if drifted:
            print("Branding drift detected in:", ", ".join(drifted), file=sys.stderr)
            print("Run `python3 scripts/sync-brand.py` to sync.", file=sys.stderr)
            return 1
        print("All branding files are in sync with brand.json.")
        return 0

    if args.icons:
        regenerate_icons(brand)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
