#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/../.." && pwd)"
OUT_DIR="${ROOT_DIR}/target/age-cctv"
TAR_URL="https://codeload.github.com/C2SP/CCTV/tar.gz/refs/heads/main"
TMP_TAR="${OUT_DIR}.tar.gz.tmp"

rm -rf "${OUT_DIR}"
mkdir -p "${OUT_DIR}"
curl -fsSL --retry 3 --retry-delay 2 "${TAR_URL}" -o "${TMP_TAR}"
tar -xzf "${TMP_TAR}" -C "${OUT_DIR}" --strip-components=2 --wildcards "*/age/*"
rm -f "${TMP_TAR}"
test -d "${OUT_DIR}/testdata"

python3 - "${OUT_DIR}/testdata" <<'PY'
import pathlib, sys, zlib
for p in pathlib.Path(sys.argv[1]).iterdir():
    if not p.is_file():
        continue
    raw = p.read_bytes()
    sep = raw.find(b"\n\n")
    if sep < 0:
        continue
    hdr = raw[:sep].decode("utf-8", errors="replace")
    if "compressed: zlib" in hdr.splitlines():
        new_hdr = "\n".join(l for l in hdr.splitlines() if l.strip() != "compressed: zlib")
        body = zlib.decompress(raw[sep + 2:])
        p.write_bytes(new_hdr.encode("utf-8") + b"\n\n" + body)
PY

echo "Fetched C2SP/CCTV age test vectors (${OUT_DIR})"
