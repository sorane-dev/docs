#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-only
"""Split a wasm-bindgen output into content-addressed static assets."""
import argparse
import base64
import hashlib
import json
import os
import subprocess
import tempfile
from pathlib import Path

CHUNK_SIZE = 20 * 1024 * 1024


def read_uleb(data: bytes, offset: int) -> tuple[int, int]:
    value = 0
    shift = 0
    while True:
        if offset >= len(data):
            raise ValueError('Truncated Wasm integer')
        byte = data[offset]
        offset += 1
        value |= (byte & 0x7F) << shift
        if byte < 0x80:
            return value, offset
        shift += 7
        if shift > 63:
            raise ValueError('Wasm integer is too large')


def strip_name_section(data: bytes) -> bytes:
    """Drop the debug name custom section. Other bytes, including other custom sections, stay."""
    if len(data) < 8 or data[:4] != b'\0asm':
        return data
    out = bytearray(data[:8])
    offset = 8
    removed = 0
    while offset < len(data):
        start = offset
        section_id = data[offset]
        offset += 1
        size, offset = read_uleb(data, offset)
        payload_end = offset + size
        if payload_end > len(data):
            raise ValueError('Wasm section exceeds file')
        drop = False
        if section_id == 0:
            name_len, name_at = read_uleb(data, offset)
            if name_at + name_len > payload_end:
                raise ValueError('Wasm custom section name exceeds section')
            drop = data[name_at:name_at + name_len] == b'name'
        if drop:
            removed += payload_end - start
        else:
            out += data[start:payload_end]
        offset = payload_end
    if removed:
        print(f'Removed {removed:,} bytes of Wasm name section')
    return bytes(out)


def sha384_sri(data: bytes) -> str:
    return 'sha384-' + base64.b64encode(hashlib.sha384(data).digest()).decode('ascii')


def compress_brotli(src: Path, dest_dir: Path) -> tuple[str, str, int]:
    """Brotli-compress `src` into `dest_dir/wasm-br.<sha256>.bin` and return (sha256, sha384_sri, size)."""
    temp = tempfile.NamedTemporaryFile(prefix='wasm-brotli-', suffix='.tmp', dir=dest_dir, delete=False)
    temp_path = Path(temp.name)
    temp.close()
    temp_path.unlink()
    try:
        subprocess.run(['node', str(Path(__file__).with_name('compress-web-wasm.mjs')), str(src), str(temp_path)], check=True)
        compressed = temp_path.read_bytes()
        encoded_hash = hashlib.sha256(compressed).hexdigest()
        encoded_sri = sha384_sri(compressed)
        encoded_name = f'wasm-br.{encoded_hash}.bin'
        temp_path.replace(dest_dir / encoded_name)
        return encoded_hash, encoded_sri, len(compressed)
    finally:
        temp_path.unlink(missing_ok=True)


def sign_manifest(manifest_path: Path, sign_keys: list[str], sign_key_ids: list[str]) -> None:
    """Emit detached `<manifest>.sig.json` conforming to `sorane-viewer-signature/1`."""
    if not sign_keys:
        return
    script = r"""
import { createHash, createPrivateKey, createPublicKey, sign as cryptoSign } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";
const [manifestPath, keysJson, idsJson] = process.argv.slice(1);
const keys = JSON.parse(keysJson);
const ids = JSON.parse(idsJson);
const manifestBytes = readFileSync(manifestPath);
const manifestSri = `sha384-${createHash("sha384").update(manifestBytes).digest("base64")}`;
const payload = Buffer.concat([
  Buffer.from(`sorane-viewer-signature/1\n${manifestSri}\n`, "utf8"),
  manifestBytes,
]);
const signatures = keys.map((keyPath, i) => {
  const privKey = createPrivateKey(readFileSync(keyPath, "utf8"));
  const kt = privKey.asymmetricKeyType;
  const alg = kt === "ed25519" ? "Ed25519" : kt === "ml-dsa-65" ? "ML-DSA-65" : kt === "ml-dsa-87" ? "ML-DSA-87" : null;
  if (!alg) throw new Error(`Unsupported signing key type: ${String(kt)}`);
  const pubKey = createPublicKey(privKey);
  const spkiDer = pubKey.export({ type: "spki", format: "der" });
  const sigBytes = cryptoSign(null, payload, privKey);
  return {
    alg,
    key_id: ids[i] || `key-${i + 1}`,
    public_key_spki_b64: Buffer.from(spkiDer).toString("base64"),
    signature_b64: Buffer.from(sigBytes).toString("base64"),
  };
});
const env = {
  schema: "sorane-viewer-signature/1",
  manifest_schema: "sorane-viewer-manifest/1",
  manifest_sha384: manifestSri,
  signed_at: new Date().toISOString(),
  signatures,
};
writeFileSync(`${manifestPath}.sig.json`, `${JSON.stringify(env, null, 2)}\n`, "utf8");
"""
    subprocess.run(
        ['node', '--input-type=module', '-e', script, str(manifest_path),
         json.dumps(sign_keys), json.dumps(sign_key_ids)],
        check=True,
    )


def split_wasm(
    path: Path,
    compress: bool = True,
    sign_keys: list[str] | None = None,
    sign_key_ids: list[str] | None = None,
) -> None:
    original = path.read_bytes()
    stripped = strip_name_section(original)
    if stripped != original:
        path.write_bytes(stripped)
    chunks = []
    digest = hashlib.sha256()
    digest384 = hashlib.sha384()
    total = 0
    with path.open('rb') as source:
        while data := source.read(CHUNK_SIZE):
            digest.update(data)
            digest384.update(data)
            total += len(data)
            sha = hashlib.sha256(data).hexdigest()
            sri = sha384_sri(data)
            name = f'ibis_office_app_bg.{sha}.chunk'
            (path.parent / name).write_bytes(data)
            chunks.append({'file': name, 'size': len(data), 'sha256': sha, 'sha384': sri})
    if not chunks:
        raise ValueError('Wasm file is empty')
    # Keep a content-addressed single Brotli asset when it fits the static
    # host's 25 MiB limit. Otherwise Brotli-compress each chunk individually so
    # both compression and splitting stay active within the 25 MiB per-file cap.
    total_sri = 'sha384-' + base64.b64encode(digest384.digest()).decode('ascii')
    manifest = {'size': total, 'sha256': digest.hexdigest(), 'sha384': total_sri, 'chunks': chunks}
    keep_br: set[str] = set()
    if compress:
        encoded_hash, encoded_sri, encoded_size = compress_brotli(path, path.parent)
        if encoded_size <= 25 * 1024 * 1024:
            keep_br.add(f'wasm-br.{encoded_hash}.bin')
            manifest['single'] = {'sha256': encoded_hash, 'sha384': encoded_sri, 'size': encoded_size}
        else:
            (path.parent / f'wasm-br.{encoded_hash}.bin').unlink(missing_ok=True)
            print(f'Brotli single is {encoded_size:,} bytes (>25 MiB); compressing {len(chunks)} chunks individually')
            for chunk in chunks:
                chunk_path = path.parent / chunk['file']
                br_hash, br_sri, br_size = compress_brotli(chunk_path, path.parent)
                if br_size <= 25 * 1024 * 1024:
                    keep_br.add(f'wasm-br.{br_hash}.bin')
                    chunk['br'] = {'sha256': br_hash, 'sha384': br_sri, 'size': br_size}
                else:
                    (path.parent / f'wasm-br.{br_hash}.bin').unlink(missing_ok=True)
    manifest_path = path.parent / 'ibis_office_app_bg.manifest.json'
    manifest_path.write_text(
        json.dumps(manifest, indent=2) + '\n', encoding='utf-8')
    effective_keys = list(sign_keys or [])
    effective_ids = list(sign_key_ids or [])
    if not effective_keys and os.environ.get('SORANE_VIEWER_SIGN_KEY'):
        effective_keys = [os.environ['SORANE_VIEWER_SIGN_KEY']]
        effective_ids = [os.environ.get('SORANE_VIEWER_SIGN_KEY_ID', 'env-key-1')]
    if effective_keys:
        sign_manifest(manifest_path, effective_keys, effective_ids)
    # The output directory belongs to this build; remove stale chunks and the
    # large original so static asset upload cannot exceed the per-file limit.
    keep = {chunk['file'] for chunk in chunks}
    for old in path.parent.glob('wasm-br.*.bin'):
        if old.name not in keep_br:
            old.unlink()
    for old in path.parent.glob('ibis_office_app_bg.*.chunk'):
        if old.name not in keep:
            old.unlink()
    path.unlink()
    path.with_suffix(path.suffix + '.size').unlink(missing_ok=True)
    single = manifest.get('single')
    if single:
        detail = f'; Brotli single is {single["size"]:,} bytes'
    elif any('br' in c for c in chunks):
        br_total = sum(c['br']['size'] for c in chunks if 'br' in c)
        detail = f'; Brotli split total is {br_total:,} bytes'
    else:
        detail = '; split delivery only'
    print(f'Split {total:,} bytes into {len(chunks)} chunks{detail}')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("path", type=Path)
    parser.add_argument("--chunks-only", action="store_true")
    parser.add_argument("--sign-key", action="append", default=[])
    parser.add_argument("--sign-key-id", action="append", default=[])
    args = parser.parse_args()
    split_wasm(args.path, compress=not args.chunks_only, sign_keys=args.sign_key, sign_key_ids=args.sign_key_id)
