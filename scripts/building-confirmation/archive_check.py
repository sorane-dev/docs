#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-only
"""Pre-submission and archive checker for building confirmation document packages."""

import argparse
import json
from pathlib import Path
import re

ALLOWED_EXTENSIONS = {
    ".pdf": "pdf",
    ".xlsx": "xlsx",
    ".docx": "docx",
    ".xdw": "docuworks",
    ".xbd": "docuworks",
    ".xml": "xml",
    ".ifc": "ifc",
}

PDFA_PART_RE = re.compile(rb"<pdfaid:part>([^<]+)</pdfaid:part>")
PDFA_CONF_RE = re.compile(rb"<pdfaid:conformance>([^<]+)</pdfaid:conformance>")


def inspect_pdf_bytes(raw: bytes) -> dict:
    has_header = raw.startswith(b"%PDF-")
    has_sig = b"/ByteRange" in raw and b"/Type /Sig" in raw.replace(b"/Type/Sig", b"/Type /Sig")
    part_m = PDFA_PART_RE.search(raw)
    conf_m = PDFA_CONF_RE.search(raw)
    pdfa_declared = None
    if part_m and conf_m:
        pdfa_declared = f"{part_m.group(1).decode('ascii', 'ignore')}{conf_m.group(1).decode('ascii', 'ignore').lower()}"
    return {
        "validHeader": has_header,
        "hasSignatureDict": has_sig,
        "pdfaDeclared": pdfa_declared,
    }


def check_directory(target_dir: Path, max_mb: int = 100) -> dict:
    if not target_dir.is_dir():
        raise ValueError(f"Not a directory: {target_dir}")

    max_bytes = max_mb * 1024 * 1024
    entries = []
    warnings = []
    errors = []

    for path in sorted(p for p in target_dir.rglob("*") if p.is_file()):
        rel = str(path.relative_to(target_dir))
        ext = path.suffix.lower()
        size = path.stat().st_size
        kind = ALLOWED_EXTENSIONS.get(ext)

        item = {
            "path": rel,
            "kind": kind or "unsupported",
            "bytes": size,
        }

        if size == 0:
            errors.append(f"{rel}: empty file")
        if size > max_bytes:
            errors.append(f"{rel}: exceeds {max_mb} MB limit ({size} bytes)")
        if kind is None:
            warnings.append(f"{rel}: unsupported extension {ext or '(none)'}")
        elif kind == "pdf":
            pdf_info = inspect_pdf_bytes(path.read_bytes())
            item["pdf"] = pdf_info
            if not pdf_info["validHeader"]:
                errors.append(f"{rel}: invalid %PDF- header")
            if pdf_info["pdfaDeclared"] is None:
                warnings.append(f"{rel}: no PDF/A XMP declaration detected")
        elif kind == "docuworks":
            warnings.append(f"{rel}: DocuWorks format; verify whether recipient requires PDF")

        entries.append(item)

    return {
        "directory": str(target_dir),
        "fileCount": len(entries),
        "files": entries,
        "warnings": warnings,
        "errors": errors,
        "ok": len(errors) == 0,
    }


def main() -> int:
    parser = argparse.ArgumentParser(description="Check building confirmation submission/archive directory")
    parser.add_argument("target_dir", type=Path)
    parser.add_argument("--max-mb", type=int, default=100)
    args = parser.parse_args()

    report = check_directory(args.target_dir, max_mb=args.max_mb)
    print(json.dumps(report, ensure_ascii=False, indent=2))
    return 0 if report["ok"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
