#!/usr/bin/env python3
"""Build the Docs v1 corporate number and trade-name dataset from NTA Unicode CSV."""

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
                    records[body] = row[6].replace("\\", "\\\\").replace("\t", "\\t").replace("\r", "\\r").replace("\n", "\\n").encode()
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
    sorted_names = sorted(set(records.values()))
    ids = {name: i for i, name in enumerate(sorted_names)}
    offsets = bytearray()
    lanes = [bytearray() for _ in range(3)]
    previous = 0
    for number in sorted(records):
        offsets.extend(varint(number - previous))
        previous = number
        for lane, byte in zip(lanes, ids[records[number]].to_bytes(3, "little")):
            lane.append(byte)
    output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=output.parent) as temp:
        stage = Path(temp) / "dataset"
        stage.mkdir()
        names = Path(temp) / "names"
        previous = b""
        with names.open("wb") as stream:
            for name in sorted_names:
                prefix = next((i for i, pair in enumerate(zip(previous, name)) if pair[0] != pair[1]), min(len(previous), len(name)))
                stream.write(bytes(varint(prefix)) + bytes(varint(len(name) - prefix)) + name[prefix:])
                previous = name
        parts = {"numbers": offsets, "names": names, "name_ids": b"".join(lanes)}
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
