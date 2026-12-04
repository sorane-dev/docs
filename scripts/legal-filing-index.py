#!/usr/bin/env python3
"""Build a local filing index and check quotes against their specified judgment PDF pages."""

import argparse
from datetime import date
import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
from urllib.parse import urlsplit


def local_file(root, name):
    relative = Path(name)
    path = (root / relative).resolve(strict=True)
    if relative.is_absolute() or not path.is_relative_to(root) or not path.is_file():
        raise ValueError(f"Expected a file inside the case folder: {name}")
    return path


def digest(path):
    value = hashlib.sha256()
    with path.open("rb") as source:
        for block in iter(lambda: source.read(1024 * 1024), b""):
            value.update(block)
    return value.hexdigest()


def file_entry(root, name):
    return {"path": name, "sha256": digest(local_file(root, name))}


def mandate_entries(root, mandates, as_of):
    entries = []
    seen_ids = set()
    for mandate in mandates:
        mandate_id = mandate["id"]
        if not isinstance(mandate_id, str) or not mandate_id.strip() or mandate_id in seen_ids:
            raise ValueError("Each mandate needs a unique nonempty ID")
        seen_ids.add(mandate_id)
        start = date.fromisoformat(mandate["startsOn"])
        end = date.fromisoformat(mandate["endsOn"]) if mandate.get("endsOn") else None
        revoked = date.fromisoformat(mandate["revokedOn"]) if mandate.get("revokedOn") else None
        if end is not None and end < start:
            raise ValueError(f"Mandate end precedes its start: {mandate_id}")
        if revoked is not None and revoked <= as_of:
            status = "revocation-recorded"
        elif as_of < start:
            status = "before-start"
        elif end is not None and as_of > end:
            status = "after-end"
        else:
            status = "within-recorded-period"
        entries.append({
            "id": mandate_id,
            "principal": mandate["principal"],
            "agent": mandate["agent"],
            "scope": mandate["scope"],
            "document": file_entry(root, mandate["file"]),
            "startsOn": start.isoformat(),
            "endsOn": end.isoformat() if end else None,
            "revokedOn": revoked.isoformat() if revoked else None,
            "localStatus": status,
            "noticeReceipts": [
                file_entry(root, file) for file in mandate.get("noticeReceipts", [])
            ],
        })
    return entries


def filing_index(case_path, office, as_of):
    root = case_path.resolve().parent
    with case_path.open(encoding="utf-8") as source:
        case = json.load(source)
    result = {"case": case["case"], "documents": [], "exhibits": [], "citations": []}
    result["documents"] = [
        {"role": document["role"], **file_entry(root, document["file"])}
        for document in case.get("documents", [])
    ]
    seen_numbers = set()
    for exhibit in case.get("exhibits", []):
        number = exhibit["number"]
        if not isinstance(number, str) or not number.strip() or number in seen_numbers:
            raise ValueError("Each exhibit needs a unique nonempty number")
        seen_numbers.add(number)
        result["exhibits"].append({
            "number": number,
            "title": exhibit["title"],
            "original": file_entry(root, exhibit["original"]),
            "forFiling": file_entry(root, exhibit["forFiling"]),
        })

    if case.get("mandates"):
        result["asOf"] = as_of.isoformat()
        result["mandates"] = mandate_entries(root, case["mandates"], as_of)

    pages_by_file = {}
    for citation in case.get("citations", []):
        name = citation["file"]
        page = citation["page"]
        quote = citation["quote"]
        source_url = urlsplit(citation["sourceUrl"])
        if source_url.scheme != "https" or not source_url.hostname or source_url.username is not None:
            raise ValueError("Judgment source URL must be an HTTPS URL")
        if type(page) is not int or page < 1 or not isinstance(quote, str) or not quote.strip():
            raise ValueError("Each citation needs a numbered page and a nonempty quote")
        if name not in pages_by_file:
            pdf = local_file(root, name)
            if pdf.suffix.lower() != ".pdf":
                raise ValueError("Judgment source must be a PDF")
            with tempfile.TemporaryDirectory() as temp:
                scratch = Path(temp)
                snapshot = scratch / "judgment.pdf"
                shutil.copyfile(pdf, snapshot)
                sha256 = digest(snapshot)
                subprocess.run(
                    [office, "--export", "txt", "--out-dir", str(scratch), str(snapshot)],
                    check=True, stdout=subprocess.DEVNULL,
                )
                text = (scratch / "judgment.txt").read_text(encoding="utf-8")
            pages_by_file[name] = (text.removesuffix("\f").split("\f"), sha256)
        pages, sha256 = pages_by_file[name]
        if page > len(pages) or quote not in pages[page - 1]:
            raise ValueError(f"Citation text does not match page {page}: {name}")
        result["citations"].append({
            "caseNumber": citation["caseNumber"], "court": citation.get("court"),
            "judgmentDate": citation.get("judgmentDate"), "sourceUrl": citation["sourceUrl"],
            "path": name, "sha256": sha256, "page": page, "quote": quote,
        })
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("case", type=Path, help="JSON index in the case folder")
    parser.add_argument("--office", default="ibisOffice", help="soraneDocs/ibisOffice command-line executable")
    parser.add_argument("--as-of", type=date.fromisoformat, default=date.today(), help="reference date (YYYY-MM-DD)")
    args = parser.parse_args()
    try:
        result = filing_index(args.case, args.office, args.as_of)
    except (OSError, ValueError, KeyError, TypeError, subprocess.CalledProcessError) as error:
        print(f"Cannot build filing index: {error}", file=sys.stderr)
        return 1
    print(json.dumps(result, ensure_ascii=False, indent=2))
    return 0


if __name__ == "__main__":
    sys.exit(main())
