#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/../.." && pwd)"
OUT_DIR="${ROOT_DIR}/target/json-test-suite"
TAR_URL="https://codeload.github.com/nst/JSONTestSuite/tar.gz/refs/heads/master"
TMP_TAR="${OUT_DIR}.tar.gz.tmp"

rm -rf "${OUT_DIR}"
mkdir -p "${OUT_DIR}"
curl -fsSL --retry 3 --retry-delay 2 "${TAR_URL}" -o "${TMP_TAR}"
tar -xzf "${TMP_TAR}" -C "${OUT_DIR}" --strip-components=1
rm -f "${TMP_TAR}"
test -d "${OUT_DIR}/test_parsing"
echo "Fetched JSONTestSuite (${OUT_DIR})"
