#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/../.." && pwd)"
OUT_DIR="${ROOT_DIR}/target/commonmark"
OUT_FILE="${OUT_DIR}/spec.json"
SPEC_URL="https://spec.commonmark.org/0.31.2/spec.json"

mkdir -p "${OUT_DIR}"
curl -fsSL --retry 3 --retry-delay 2 "${SPEC_URL}" -o "${OUT_FILE}.tmp"
python3 - "${OUT_FILE}.tmp" <<'PY'
import json, sys
with open(sys.argv[1], "r", encoding="utf-8") as f:
    data = json.load(f)
assert isinstance(data, list) and len(data) == 652, f"unexpected example count: {len(data)}"
PY
mv "${OUT_FILE}.tmp" "${OUT_FILE}"
echo "Fetched CommonMark 0.31.2 spec (${OUT_FILE})"
