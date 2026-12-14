#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/../.." && pwd)"
OUT_DIR="${ROOT_DIR}/target/pulldown-specs"
BASE_URL="https://raw.githubusercontent.com/pulldown-cmark/pulldown-cmark/master/pulldown-cmark/specs"

mkdir -p "${OUT_DIR}"

for name in footnotes.txt table.txt strikethrough.txt heading_attrs.txt math.txt; do
    url="${BASE_URL}/${name}"
    out="${OUT_DIR}/${name}"
    curl -fsSL --retry 3 --retry-delay 2 "${url}" -o "${out}.tmp"
    grep -q 'example$' "${out}.tmp"
    mv "${out}.tmp" "${out}"
    echo "Fetched pulldown-cmark spec (${out})"
done
