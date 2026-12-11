#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/../.." && pwd)"
OUT_DIR="${ROOT_DIR}/target/markdown-it"
mkdir -p "${OUT_DIR}"

for name in tables.txt strikethrough.txt; do
  url="https://raw.githubusercontent.com/markdown-it/markdown-it/master/test/fixtures/markdown-it/${name}"
  dest="${OUT_DIR}/${name}"
  curl -fsSL --retry 3 --retry-delay 2 "${url}" -o "${dest}.tmp"
  grep -q '^\.$' "${dest}.tmp"
  mv "${dest}.tmp" "${dest}"
  echo "Fetched ${dest}"
done
