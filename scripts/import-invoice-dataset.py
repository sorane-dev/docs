#!/usr/bin/env python3
"""Build a local invoice registration snapshot from NTA full CSV downloads."""

import argparse
import csv
import gzip
import io
import os

import re
import struct
import tempfile
import zipfile
from contextlib import contextmanager
from datetime import date
from pathlib import Path

CSV_NAME = re.compile(r"[hjk]_all_([0-9]{8})(?:_[0-9]+)?\.csv")
NUMBER = re.compile(r"T([0-9]{13})")
MAX_ROWS = 16_000_000


@contextmanager
def sources(path):
    if path.suffix.lower() == ".zip":
        with zipfile.ZipFile(path) as archive:
            names = [name for name in archive.namelist() if name.lower().endswith(".csv")]
            if len(names) != 1:
                raise ValueError(f"{path}: expected one CSV in the official ZIP")
            with archive.open(names[0]) as raw, io.TextIOWrapper(raw, encoding="utf-8-sig", newline="") as stream:
                yield Path(names[0]).name, stream
    else:
        with path.open(encoding="utf-8-sig", newline="") as stream:
            yield path.name, stream


def read_date(value):
    return int(date.fromisoformat(value).strftime("%Y%m%d"))


def records_from(paths):
    intervals = {}
    snapshot = None
    for path in paths:
        with sources(path) as (name, stream):
            match = CSV_NAME.fullmatch(name)
            if not match:
                raise ValueError(f"{path}: expected an official full-download CSV filename")
            raw_date = match[1]
            day = read_date(f"{raw_date[:4]}-{raw_date[4:6]}-{raw_date[6:]}")
            if snapshot is not None and day != snapshot:
                raise ValueError("all input files must be from the same snapshot")
            snapshot = day
            reader = csv.reader(stream, strict=True)
            for row in reader:
                if len(row) != 24 or row[2] not in {"01", "02", "03", "04"}:
                    raise ValueError(f"{path}:{reader.line_num}: unexpected full-download record")
                number = NUMBER.fullmatch(row[1])
                if not number:
                    raise ValueError(f"{path}:{reader.line_num}: invalid invoice registration number")
                start = read_date(row[7])
                ends = [read_date(value) for value in row[9:11] if value]
                if (row[2] == "03" and not row[10]) or (row[2] == "04" and not row[9]):
                    raise ValueError(f"{path}:{reader.line_num}: missing effective end date")
                end = min(ends, default=0)
                if end and end < start:
                    if not row[9] or read_date(row[9]) != end:
                        raise ValueError(f"{path}:{reader.line_num}: expiry before registration")
                    # A retroactive cancellation can make the entire period ineffective.
                    end = start
                key = (int(number[1]), start)
                earlier = intervals.get(key, 0)
                if end and earlier and end != earlier:
                    raise ValueError(f"{path}:{reader.line_num}: conflicting interval end dates")
                intervals[key] = end or earlier
    if not intervals or len(intervals) > MAX_ROWS:
        raise ValueError("invoice snapshot has an unsupported number of records")
    rows = sorted(intervals.items())
    for ((prior_number, _), prior_end), ((number, start), _) in zip(rows, rows[1:]):
        if prior_number == number and (prior_end == 0 or prior_end > start):
            raise ValueError("overlapping registration periods")
    return snapshot, rows


def build(paths, output):
    snapshot, rows = records_from(paths)
    output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=output.parent) as temp:
        stage = Path(temp) / output.name
        with stage.open("wb") as raw, gzip.GzipFile(filename="", mode="wb", fileobj=raw, mtime=0) as stream:
            stream.write(struct.pack("<8sII", b"IBISINV1", snapshot, len(rows)))
            for (number, start), end in rows:
                stream.write(struct.pack("<QII", number, start, end))
        if stage.stat().st_size > 64 * 1024 * 1024:
            raise ValueError("invoice snapshot exceeds the browser import size limit")
        # Publish only a fully written asset and preserve any existing file.
        os.link(stage, output)
    return snapshot, len(rows)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("-o", "--output", required=True, type=Path)
    parser.add_argument("sources", nargs="+", type=Path)
    args = parser.parse_args()
    try:
        snapshot, records = build(args.sources, args.output)
    except (ValueError, OSError, csv.Error, zipfile.BadZipFile) as error:
        parser.exit(1, f"{error}\n")
    print(f"{snapshot}: {records:,} registration periods")


if __name__ == "__main__":
    main()
