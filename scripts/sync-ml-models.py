#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-only
# Copyright (c) ibis inc. and masanork
# Additional terms under AGPL-3.0 section 7(b): see NOTICE.
"""Generate www/ml-models.ts from data/ml-models.json (single source of truth)."""

import argparse
import json
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
MANIFEST_PATH = ROOT / "data" / "ml-models.json"
OUT_PATH = ROOT / "www" / "ml-models.ts"


def ts_string(value: str) -> str:
    return "'" + value.replace("\\", "\\\\").replace("'", "\\'") + "'"


def format_model(entry: dict) -> str:
    return "\n".join([
        "  {",
        f"    id: {ts_string(entry['id'])},",
        f"    filename: {ts_string(entry['filename'])},",
        f"    sha256: {ts_string(entry['sha256'])},",
        f"    approxSizeBytes: {entry['approxSizeBytes']},",
        f"    directUrl: {ts_string(entry['url'])},",
        f"    contentType: {ts_string(entry['contentType'])},",
        "  },",
    ])


def format_license(entry: dict) -> str:
    return "\n".join([
        "  {",
        f"    filename: {ts_string(entry['filename'])},",
        f"    upstreamUrl: {ts_string(entry['upstreamUrl'])},",
        f"    contentType: {ts_string(entry['contentType'])},",
        "  },",
    ])


def render(manifest: dict) -> str:
    ocr = manifest["ocr"]
    asr = manifest["asr"]
    ocr_models = "\n".join(format_model(m) for m in ocr["models"])
    ocr_licenses = "\n".join(format_license(l) for l in ocr["licenses"])
    asr_models = "\n".join(format_model(m) for m in asr["models"])
    asr_licenses = "\n".join(format_license(l) for l in asr["licenses"])

    return f"""// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
// AUTO-GENERATED from data/ml-models.json by scripts/sync-ml-models.py. Do not edit manually.

export interface MlModelManifestEntry {{
  readonly id: string;
  readonly filename: string;
  readonly sha256: string;
  readonly approxSizeBytes: number;
  readonly directUrl: string;
  readonly contentType: string;
}}

export interface MlLicenseAssetEntry {{
  readonly filename: string;
  readonly upstreamUrl: string;
  readonly contentType: string;
}}

export const NDL_DIRECT_BASE_URL = {ts_string(ocr['baseUrl'])};
export const OCR_PROXY_PREFIX = {ts_string(ocr['proxyPrefix'])};
export const ASR_PROXY_PREFIX = {ts_string(asr['proxyPrefix'])};

export const CORE_OCR_MODELS: readonly MlModelManifestEntry[] = Object.freeze([
{ocr_models}
]);

export const CORE_OCR_LICENSES: readonly MlLicenseAssetEntry[] = Object.freeze([
{ocr_licenses}
]);

export const CORE_ASR_MODELS: readonly MlModelManifestEntry[] = Object.freeze([
{asr_models}
]);

export const CORE_ASR_LICENSES: readonly MlLicenseAssetEntry[] = Object.freeze([
{asr_licenses}
]);
"""


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--check",
        action="store_true",
        help="Fail with non-zero status if www/ml-models.ts differs from generated output.",
    )
    args = parser.parse_args()

    manifest = json.loads(MANIFEST_PATH.read_text(encoding="utf-8"))
    rendered = render(manifest)
    if args.check:
        current = OUT_PATH.read_text(encoding="utf-8") if OUT_PATH.exists() else ""
        if current != rendered:
            sys.stderr.write(
                "www/ml-models.ts is out of sync with data/ml-models.json; run python3 scripts/sync-ml-models.py\n"
            )
            return 1
        return 0

    OUT_PATH.write_text(rendered, encoding="utf-8")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
