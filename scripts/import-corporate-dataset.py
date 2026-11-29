#!/usr/bin/env python3
"""Build the Docs v1 corporate number, trade-name, and address dataset from NTA Unicode CSV."""

import argparse
import csv
import hashlib
import io
import json
import subprocess
import tempfile
import zipfile
from datetime import date
from pathlib import Path


def varint(value):
    while value >= 128:
        yield (value & 127) | 128
        value >>= 7
    yield value


def escape(text):
    return text.replace("\\", "\\\\").replace("\t", "\\t").replace("\r", "\\r").replace("\n", "\\n").encode()


def read_records(archive_path):
    records = {}
    with zipfile.ZipFile(archive_path) as archive:
        for member in archive.infolist():
            if not member.filename.lower().endswith(".csv"):
                continue
            with archive.open(member) as raw, io.TextIOWrapper(raw, encoding="utf-8-sig", newline="") as source:
                for row in csv.reader(source, strict=True):
                    if len(row) != 30:
                        raise ValueError("expected 30 columns in NTA Unicode CSV")
                    if row[29] == "1" or row[23] != "1":
                        continue
                    number = row[1]
                    if len(number) != 13 or not number.isascii() or not number.isdecimal():
                        raise ValueError("invalid corporate number")
                    body = int(number[1:])
                    check = 9 - sum(int(d) * (1 + i % 2) for i, d in enumerate(reversed(number[1:]))) % 9
                    if int(number[0]) != check or body in records:
                        raise ValueError("invalid checksum or duplicate corporate number")
                    address = row[16] or "".join(row[9:12])
                    records[body] = (escape(row[6]), escape(address))
    if not records:
        raise ValueError("no public corporate records in archive")
    return records


def file_info(path):
    sha = hashlib.sha256()
    with path.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            sha.update(chunk)
    return {"filename": path.name, "bytes": path.stat().st_size, "sha256": sha.hexdigest()}


def build(archive, output, snapshot):
    records = read_records(archive)
    ordered = sorted(records)
    offsets = bytearray()
    previous = 0
    for number in ordered:
        offsets.extend(varint(number - previous))
        previous = number

    output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=output.parent) as temp:
        stage = Path(temp) / "dataset"
        stage.mkdir()
        parts = {"numbers": offsets}
        for column, text_key, ids_key in [(0, "names", "name_ids"), (1, "addresses", "address_ids")]:
            text_path = Path(temp) / text_key
            texts = sorted({record[column] for record in records.values()})
            ids = {text: index for index, text in enumerate(texts)}
            lanes = [bytearray() for _ in range(3)]
            for number in ordered:
                for lane, byte in zip(lanes, ids[records[number][column]].to_bytes(3, "little")):
                    lane.append(byte)
            previous = b""
            with text_path.open("wb") as stream:
                for text in texts:
                    prefix = next((i for i, pair in enumerate(zip(previous, text)) if pair[0] != pair[1]), min(len(previous), len(text)))
                    stream.write(bytes(varint(prefix)) + bytes(varint(len(text) - prefix)) + text[prefix:])
                    previous = text
            parts[text_key] = text_path
            parts[ids_key] = b"".join(lanes)
        assets = {}
        for key, value in parts.items():
            args = ["zstd", "-q", "-19", "-T1", "-c"]
            path = stage / f"{key.replace('_', '-')}.zst"
            with path.open("wb") as stream:
                if isinstance(value, Path):
                    subprocess.run([*args, value], stdout=stream, check=True)
                else:
                    subprocess.run(args, input=value, stdout=stream, check=True)
            assets[key] = file_info(path)
        manifest = {
            "dataset": "nta-corporate",
            "format_version": 1,
            "snapshot_date": snapshot.isoformat(),
            "rows": len(records),
            "assets": assets,
            "source": {
                **file_info(archive),
                "url": "https://www.houjin-bangou.nta.go.jp/download/zenken/",
                "attribution": "国税庁法人番号公表サイトの全国版をsoraneDocsが加工して作成",
            },
        }
        (stage / "manifest.json").write_text(json.dumps(manifest, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
        if output.exists():
            raise FileExistsError(output)
        stage.rename(output)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--snapshot-date", required=True, type=date.fromisoformat)
    args = parser.parse_args()
    build(args.archive, args.output, args.snapshot_date)
