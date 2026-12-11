#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-only
"""Pack the verified AppImage as an executable at the root of a ZIP."""

import argparse
from pathlib import Path
import shutil
import stat
from zipfile import ZipFile, ZipInfo


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("appimage", type=Path)
    parser.add_argument("zip", type=Path)
    args = parser.parse_args()

    entry = ZipInfo.from_file(args.appimage, arcname="soraneDocs.AppImage")
    entry.create_system = 3  # Record Unix mode even if the source artifact lost its execute bit.
    entry.external_attr = (stat.S_IFREG | 0o755) << 16
    with args.appimage.open("rb") as source, ZipFile(args.zip, "x") as archive:
        with archive.open(entry, "w") as packed:
            shutil.copyfileobj(source, packed, length=1024 * 1024)


if __name__ == "__main__":
    main()
