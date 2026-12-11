#!/usr/bin/env python3
"""Prepare signed Sorane Docs update metadata; never publishes or creates a key."""
import argparse
import hashlib
import json
import re
import subprocess
import time
from pathlib import Path

TARGETS = {"macos-arm64", "macos-x64", "windows-x64", "linux-x64-appimage", "linux-arm64-appimage"}
ALGS = {
    "ed25519": (64, None),
    "ml-dsa-65": (None, 3309),
    "ed25519+ml-dsa-65": (64, 3309),
    "slh-dsa-sha2-128f": (None, 17088),
    "slh-dsa-sha2-256f": (None, 49856),
    "fn-dsa-512": (None, None),
    "ed25519+slh-dsa-sha2-128f": (64, 17088),
    "ed25519+fn-dsa-512": (64, None),
}


def sign_raw(openssl: str, key_path: Path, data_path: Path, out_path: Path, expected_len: int | None) -> bytes:
    subprocess.run(
        [openssl, "pkeyutl", "-sign", "-rawin", "-inkey", str(key_path), "-in", str(data_path), "-out", str(out_path)],
        check=True,
    )
    raw = out_path.read_bytes()
    out_path.unlink()
    if expected_len is not None and len(raw) != expected_len:
        raise ValueError(f"expected {expected_len}-byte signature, got {len(raw)}")
    if not raw:
        raise ValueError("empty signature")
    return raw


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--version", required=True)
    parser.add_argument("--alg", default="ed25519", choices=sorted(ALGS), help="signature algorithm (default: ed25519)")
    parser.add_argument("--private-key", type=Path, required=True, help="offline PEM private key (or Ed25519 key for hybrid)")
    parser.add_argument("--pqc-private-key", type=Path, help="offline PQC PEM private key (required for ed25519+<pqc> hybrids)")
    parser.add_argument("--out", type=Path, required=True, help="new empty output directory")
    parser.add_argument("--openssl", default="openssl", help="OpenSSL 3 executable (macOS system LibreSSL does not support Ed25519/PQC signing)")
    parser.add_argument("--days", type=int, default=14, choices=range(1, 32))
    parser.add_argument("artifact", nargs="+", help="target=path")
    args = parser.parse_args()
    ed_len, pqc_len = ALGS[args.alg]
    if ed_len is not None and "+" in args.alg and args.pqc_private_key is None:
        parser.error(f"--pqc-private-key is required for hybrid algorithm {args.alg}")
    if not re.fullmatch(r"[0-9]{1,9}(?:\.[0-9]{1,9})*", args.version):
        parser.error("invalid numeric version")
    artifacts, seen, filenames = [], set(), set()
    for item in args.artifact:
        target, sep, path = item.partition("=")
        file = Path(path)
        if not sep or target not in TARGETS or target in seen or not re.fullmatch(r"[A-Za-z0-9_-][A-Za-z0-9_.-]{0,179}", file.name) or ".." in file.name:
            parser.error("invalid target, duplicate target, or unsafe filename")
        if file.name in filenames:
            parser.error("artifact filenames must be unique across targets")
        seen.add(target)
        filenames.add(file.name)
        digest, size = hashlib.sha256(), 0
        with file.open("rb") as src:
            while chunk := src.read(1024 * 1024):
                size += len(chunk)
                digest.update(chunk)
        if not 0 < size <= 2 * 1024 * 1024 * 1024:
            parser.error("invalid artifact size")
        artifacts.append(dict(target=target, filename=file.name, size=size, sha256=digest.hexdigest()))
    if len(artifacts) > 16:
        parser.error("too many artifacts")
    args.out.mkdir(parents=True, exist_ok=False)
    now = int(time.time())
    manifest = dict(schema=1)
    if args.alg != "ed25519":
        manifest["alg"] = args.alg
    manifest.update(product="Sorane Docs", channel="stable", version=args.version,
                    issued_at=now, expires_at=now + args.days * 86400, artifacts=artifacts)
    path = args.out / "sorane-update.json"
    path.write_bytes((json.dumps(manifest, ensure_ascii=False, separators=(",", ":")) + "\n").encode())
    sig_tmp = args.out / "signature.bin"
    if "+" in args.alg:
        raw = sign_raw(args.openssl, args.private_key, path, sig_tmp, ed_len)
        raw += sign_raw(args.openssl, args.pqc_private_key, path, sig_tmp, pqc_len)
    elif ed_len is not None:
        raw = sign_raw(args.openssl, args.private_key, path, sig_tmp, ed_len)
    else:
        raw = sign_raw(args.openssl, args.private_key, path, sig_tmp, pqc_len)
    (args.out / "sorane-update.json.sig").write_text(raw.hex() + "\n", encoding="ascii")
    print(f"Prepared {path} and its detached {args.alg} signature; no files were published.")


if __name__ == "__main__":
    main()
