#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/../.." && pwd)"
OUT_DIR="${ROOT_DIR}/target/gfm"
OUT_FILE="${OUT_DIR}/extensions.txt"
SPEC_URL="https://raw.githubusercontent.com/github/cmark-gfm/master/test/extensions.txt"

mkdir -p "${OUT_DIR}"
curl -fsSL --retry 3 --retry-delay 2 "${SPEC_URL}" -o "${OUT_FILE}.tmp"
grep -q '^## Tables' "${OUT_FILE}.tmp"
mv "${OUT_FILE}.tmp" "${OUT_FILE}"
echo "Fetched cmark-gfm extensions (${OUT_FILE})"

PATHOLOGICAL_URL="https://raw.githubusercontent.com/github/cmark-gfm/master/test/pathological_tests.py"
PATHOLOGICAL_OUT="${OUT_DIR}/pathological_tests.py"
curl -fsSL --retry 3 --retry-delay 2 "${PATHOLOGICAL_URL}" -o "${PATHOLOGICAL_OUT}.tmp"
grep -q 'pathological = {' "${PATHOLOGICAL_OUT}.tmp"
mv "${PATHOLOGICAL_OUT}.tmp" "${PATHOLOGICAL_OUT}"
echo "Fetched cmark-gfm pathological tests (${PATHOLOGICAL_OUT})"

REGRESSION_URL="https://raw.githubusercontent.com/github/cmark-gfm/master/test/regression.txt"
REGRESSION_OUT="${OUT_DIR}/regression.txt"
curl -fsSL --retry 3 --retry-delay 2 "${REGRESSION_URL}" -o "${REGRESSION_OUT}.tmp"
grep -q 'example' "${REGRESSION_OUT}.tmp"
mv "${REGRESSION_OUT}.tmp" "${REGRESSION_OUT}"
echo "Fetched cmark-gfm regression tests (${REGRESSION_OUT})"
