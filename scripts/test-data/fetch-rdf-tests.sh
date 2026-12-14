#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/../.." && pwd)"
OUT_DIR="${ROOT_DIR}/target/rdf-tests"
TAR_URL="https://codeload.github.com/w3c/rdf-tests/tar.gz/refs/heads/main"
TMP_TAR="${OUT_DIR}.tar.gz.tmp"

rm -rf "${OUT_DIR}"
mkdir -p "${OUT_DIR}"
curl -fsSL --retry 3 --retry-delay 2 "${TAR_URL}" -o "${TMP_TAR}"
tar -xzf "${TMP_TAR}" -C "${OUT_DIR}" --strip-components=1 \
  --wildcards "*/rdf/rdf11/rdf-turtle/*" "*/rdf/rdf11/rdf-n-triples/*" "*/rdf/rdf11/rdf-n-quads/*" "*/rdf/rdf11/rdf-trig/*" "*/rdf/rdf11/rdf-xml/*"
rm -f "${TMP_TAR}"
test -f "${OUT_DIR}/rdf/rdf11/rdf-turtle/manifest.ttl"
echo "Fetched w3c/rdf-tests (${OUT_DIR})"
