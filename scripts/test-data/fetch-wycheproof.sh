#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/../.." && pwd)"
OUT_DIR="${ROOT_DIR}/target/wycheproof"
BASE_URL="https://raw.githubusercontent.com/C2SP/wycheproof/main/testvectors_v1"

mkdir -p "${OUT_DIR}"

for name in \
  x25519_test.json \
  chacha20_poly1305_test.json \
  aes_gcm_test.json \
  ed25519_test.json \
  ecdsa_secp256r1_sha256_test.json \
  ecdsa_secp384r1_sha384_test.json \
  hkdf_sha256_test.json \
  hmac_sha256_test.json
do
  dest="${OUT_DIR}/${name}"
  curl -fsSL --retry 3 --retry-delay 2 "${BASE_URL}/${name}" -o "${dest}.tmp"
  grep -q '"testGroups"' "${dest}.tmp"
  mv "${dest}.tmp" "${dest}"
  echo "Fetched ${dest}"
done
