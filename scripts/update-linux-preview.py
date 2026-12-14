#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-only
"""Check or install the latest verified soraneDocs Linux x64 preview."""

import argparse
import errno
import fcntl
import os
from pathlib import Path
import platform
import re
import shutil
import stat
import subprocess
import tempfile
from zipfile import BadZipFile, ZipFile

REPOSITORY = "sorane-dev/docs"
SOURCE_REF = "refs/heads/sorane"
SIGNER = f"{REPOSITORY}/.github/workflows/linux-appimage-builder.yml"
SIGNER_DIGEST = "0ea0a290aaef5c68c8a2160d7ada061a3c6d5d93"
TAG = re.compile(r"sorane-linux-v(\d+\.\d+\.\d+-build([1-9]\d*))")
BUILD_ATTR = "user.sorane.preview-build"
IMAGE_NAME = "soraneDocs.AppImage"
BUNDLE_NAME = "desktop-linux-x64-ci.AppImage.intoto.jsonl"
MAX_IMAGE_SIZE = 1024**3


def gh(*args, capture=False):
    return subprocess.run(
        ["gh", *args], check=True, text=True, env={**os.environ, "GH_HOST": "github.com"},
        stdout=subprocess.PIPE if capture else None,
    ).stdout


def latest_preview():
    releases = gh(
        "api", "--paginate", f"repos/{REPOSITORY}/releases?per_page=100",
        "--jq", '.[] | select(.prerelease and (.draft | not)) | .tag_name',
        capture=True,
    ).splitlines()
    previews = {}
    for tag in releases:
        match = TAG.fullmatch(tag)
        if match:
            version, number = match.groups()
            build = int(number)
            if build in previews:
                raise ValueError(f"Multiple Linux preview releases for build {build}")
            previews[build] = (tag, f"Docs-{version}-Linux-x64.zip")
    if not previews:
        raise ValueError("No published Linux x64 previews found")
    build = max(previews)
    return build, *previews[build]


def installed_build(image, first_build):
    try:
        build = int(os.getxattr(image, BUILD_ATTR))
    except OSError as error:
        if error.errno != errno.ENODATA:
            raise
        if first_build is None:
            raise ValueError("Pass --current-build with the installed build number from Help → About") from error
        return first_build
    if build < 1 or (first_build is not None and first_build != build):
        raise ValueError(f"Installed AppImage is marked as build {build}")
    return build


def check_header(image):
    header = image.read(20)
    if (len(header) != 20 or header[:6] != b"\x7fELF\x02\x01"
            or header[8:11] != b"AI\x02" or header[18:20] != b"\x3e\x00"):
        raise ValueError("Expected a Linux x64 Type 2 AppImage")


def fetch_candidate(tag, zip_name, directory):
    source = gh("api", f"repos/{REPOSITORY}/commits/{tag}",
                "--jq", ".sha", capture=True).strip()
    if not re.fullmatch(r"[0-9a-f]{40}", source):
        raise ValueError("Invalid source commit for preview tag")
    gh("attestation", "verify", "--help", capture=True)
    gh("release", "download", tag, "--repo", REPOSITORY,
       "--pattern", zip_name, "--pattern", BUNDLE_NAME, "--dir", str(directory))
    candidate = directory / IMAGE_NAME
    with ZipFile(directory / zip_name) as archive:
        entries = archive.infolist()
        if (len(entries) != 1 or entries[0].filename != IMAGE_NAME
                or not stat.S_ISREG(entries[0].external_attr >> 16)
                or not 20 <= entries[0].file_size <= MAX_IMAGE_SIZE):
            raise ValueError("Unexpected Linux preview ZIP contents")
        with archive.open(entries[0]) as packed, candidate.open("xb") as unpacked:
            shutil.copyfileobj(packed, unpacked, length=1024**2)
        with candidate.open("rb") as unpacked:
            check_header(unpacked)
    gh("attestation", "verify", str(candidate), "--bundle", str(directory / BUNDLE_NAME),
       "--repo", REPOSITORY, "--signer-workflow", SIGNER, "--signer-digest", SIGNER_DIGEST,
       "--source-ref", SOURCE_REF, "--source-digest", source, "--deny-self-hosted-runners")
    return candidate


def update(path, first_build, apply):
    if platform.system() != "Linux" or platform.machine() != "x86_64":
        raise ValueError("This updater requires Linux x86_64")
    path = path.parent.resolve(strict=True) / path.name
    fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    with os.fdopen(fd, "rb") as installed:
        original = os.fstat(fd)
        if not stat.S_ISREG(original.st_mode) or original.st_uid != os.getuid():
            raise ValueError("Choose a regular AppImage owned by your user")
        check_header(installed)
        fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        if not os.path.samestat(original, path.lstat()):
            raise ValueError("The installed AppImage changed; retry the update check")
        current = installed_build(fd, first_build)
        build, tag, zip_name = latest_preview()
        if build <= current:
            print(f"Installed build {current} is up to date (latest preview: {build}).")
            return
        print(f"Preview build {build} is available (installed: {current}).", flush=True)
        if not apply:
            return

        backup = path.with_name(path.name + ".previous")
        if os.path.lexists(backup):
            if (not stat.S_ISREG(backup.lstat().st_mode)
                    or installed_build(backup, None) > current):
                raise ValueError(f"Preserve the existing backup before updating: {backup}")
        with tempfile.TemporaryDirectory(prefix=".sorane-update-", dir=path.parent) as temporary:
            directory = Path(temporary)
            candidate = fetch_candidate(tag, zip_name, directory)
            os.setxattr(candidate, BUILD_ATTR, str(build).encode("ascii"))
            candidate.chmod(stat.S_IMODE(original.st_mode) & 0o777)
            with candidate.open("rb") as staged:
                os.fsync(staged.fileno())
            current_stat = path.lstat()
            if not os.path.samestat(original, current_stat) or original.st_mtime_ns != current_stat.st_mtime_ns:
                raise ValueError("The installed AppImage changed during download")
            os.setxattr(fd, BUILD_ATTR, str(current).encode("ascii"))
            old_link = directory / "previous"
            os.link(path, old_link, follow_symlinks=False)
            os.replace(old_link, backup)
            os.replace(candidate, path)
        print(f"Installed build {build}. Previous AppImage: {backup}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("appimage", type=Path, help="path to the installed AppImage")
    parser.add_argument("--current-build", type=int, help="installed build number for an AppImage without an updater marker")
    parser.add_argument("--apply", action="store_true", help="download and replace the AppImage after closing soraneDocs")
    args = parser.parse_args()
    if args.current_build is not None and args.current_build < 1:
        parser.error("--current-build must be positive")
    try:
        update(args.appimage, args.current_build, args.apply)
    except (OSError, ValueError, BadZipFile, subprocess.CalledProcessError) as error:
        parser.exit(1, f"Update failed: {error}\n")


if __name__ == "__main__":
    main()
