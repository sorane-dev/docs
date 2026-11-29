#!/usr/bin/env python3
"""Convert a Digital Agency town master into the Docs ABR v1 dataset."""

import argparse
import csv
import gzip
import hashlib
import io
import json
import shutil
import subprocess
import tempfile
import zipfile
from contextlib import contextmanager
from datetime import date
from pathlib import Path

SOURCE_URL = "https://data.address-br.digital.go.jp/mt_town/mt_town_all.csv.zip"
COLUMNS = (
    "lg_code", "machiaza_id", "machiaza_type", "pref", "county", "city",
    "ward", "oaza_cho", "chome", "koaza", "machiaza_dist", "status_flg",
    "efct_date", "ablt_date",
)


@contextmanager
def open_source(path):
    if path.suffix.lower() == ".zip":
        with zipfile.ZipFile(path) as archive:
            files = [name for name in archive.namelist() if name.lower().endswith(".csv")]
            if len(files) != 1:
                raise ValueError("expected exactly one town CSV in the source ZIP")
            with archive.open(files[0]) as raw, io.TextIOWrapper(
                raw, encoding="utf-8-sig", newline=""
            ) as source:
                yield source
    else:
        with path.open(encoding="utf-8-sig", newline="") as source:
            yield source


def current_town_rows(source):
    """Adapt the current official schema to the fixed Docs v1 columns."""
    reader = csv.DictReader(source, strict=True)
    headers = reader.fieldnames or []
    missing = set(COLUMNS) - set(headers)
    if missing:
        raise ValueError(f"missing ABR CSV columns: {', '.join(sorted(missing))}")
    if len(set(headers)) != len(headers):
        raise ValueError("duplicate ABR CSV column names")
    for row in reader:
        if None in row or any(value is None for value in row.values()):
            raise ValueError(f"unexpected field count at CSV line {reader.line_num}")
        for column, width in (("lg_code", 6), ("machiaza_id", 7)):
            value = row[column]
            if len(value) != width or not value.isascii() or not value.isdecimal():
                raise ValueError(f"invalid {column} at CSV line {reader.line_num}")
        yield [row[column] for column in COLUMNS]


def file_info(path):
    digest = hashlib.sha256()
    with path.open("rb") as source:
        for block in iter(lambda: source.read(1024 * 1024), b""):
            digest.update(block)
    return {"filename": path.name, "bytes": path.stat().st_size, "sha256": digest.hexdigest()}


def build_dataset(source_path, output, snapshot_date, source_url, compression):
    output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=output.parent) as workspace:
        stage = Path(workspace) / "dataset"
        stage.mkdir()
        csv_path = Path(workspace) / "town.csv"
        with open_source(source_path) as source, csv_path.open(
            "w", encoding="utf-8", newline=""
        ) as target:
            writer = csv.writer(target, lineterminator="\n")
            writer.writerow(COLUMNS)
            rows = 0
            for row in current_town_rows(source):
                writer.writerow(row)
                rows += 1
        if not rows:
            raise ValueError("ABR CSV has no town records")
        if compression == "gzip":
            compressed = stage / "town.csv.gz"
            with csv_path.open("rb") as source, compressed.open("wb") as target:
                with gzip.GzipFile(filename="", mode="wb", fileobj=target, mtime=0) as zipped:
                    shutil.copyfileobj(source, zipped)
        else:
            compressed = stage / "town.csv.zst"
            with compressed.open("wb") as target:
                subprocess.run(["zstd", "-q", "-12", "-T1", "--check", "-c", csv_path],
                               stdout=target, check=True)
        manifest = {
            "dataset": "abr-town",
            "format_version": 1,
            "snapshot_date": snapshot_date.isoformat(),
            "source": {
                **file_info(source_path),
                "url": source_url,
                "attribution": "デジタル庁の町字マスターを soraneDocs が加工して作成",
                "terms_url": "https://www.digital.go.jp/policies/base_registry_address_tos",
            },
            "rows": rows,
            "columns": COLUMNS,
            "csv": file_info(csv_path),
            "asset": {**file_info(compressed), "compression": compression},
        }
        (stage / "manifest.json").write_text(
            json.dumps(manifest, ensure_ascii=False, indent=2) + "\n", encoding="utf-8"
        )
        output.mkdir()
        try:
            (stage / compressed.name).rename(output / compressed.name)
            (stage / "manifest.json").rename(output / "manifest.json")
        except OSError:
            shutil.rmtree(output)
            raise
    return manifest


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path, help="official town CSV or single-CSV ZIP")
    parser.add_argument("output", type=Path, help="new directory for the distribution files")
    parser.add_argument("--snapshot-date", type=date.fromisoformat, required=True)
    parser.add_argument("--source-url", default=SOURCE_URL)
    parser.add_argument("--compression", choices=("zstd", "gzip"), default="zstd")
    args = parser.parse_args()
    try:
        manifest = build_dataset(args.source, args.output, args.snapshot_date, args.source_url, args.compression)
    except (ValueError, OSError, csv.Error, zipfile.BadZipFile, subprocess.SubprocessError) as error:
        parser.exit(1, f"{error}\n")
    print(f'{manifest["rows"]:,} rows, {manifest["asset"]["bytes"]:,} compressed bytes')


if __name__ == "__main__":
    main()
