#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/../.." && pwd)"
OUT_DIR="${ROOT_DIR}/target/toml-test"
TAR_URL="https://codeload.github.com/toml-lang/toml-test/tar.gz/refs/heads/main"
TMP_TAR="${OUT_DIR}.tar.gz.tmp"

rm -rf "${OUT_DIR}"
mkdir -p "${OUT_DIR}"
curl -fsSL --retry 3 --retry-delay 2 "${TAR_URL}" -o "${TMP_TAR}"
tar -xzf "${TMP_TAR}" -C "${OUT_DIR}" --strip-components=1
rm -f "${TMP_TAR}"
test -d "${OUT_DIR}/tests/valid"
echo "Fetched toml-test (${OUT_DIR})"
