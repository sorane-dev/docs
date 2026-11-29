#!/bin/sh
# Download the optional public XBD (DocuWorks Binder) samples.
set -eu

if [ "$#" -ne 1 ] || [ -z "$1" ]; then
    printf 'Usage: %s CORPUS_DIR\n' "$0" >&2
    exit 2
fi

mkdir -p -- "$1"
destination=$(cd -- "$1" && pwd)
scratch=$(mktemp -d "$destination/.xbd-download.XXXXXX")
trap 'rm -rf -- "$scratch"' EXIT
trap 'exit 1' HUP INT TERM

download() {
    name=$1
    url=$2
    printf 'Downloading %s\n' "$name"
    curl --fail --silent --show-error --location --retry 2 \
        --proto '=https' --proto-redir '=https' --max-time 60 \
        --output "$scratch/$name" "$url"
    # DocuWorks files begin with 60 0e; reject HTML error pages returned as HTTP 200.
    if [ "$(LC_ALL=C od -An -N2 -tx1 "$scratch/$name" | tr -d '[:space:]')" != 600e ]; then
        printf 'Not a DocuWorks file: %s\n' "$url" >&2
        exit 1
    fi
}

download codelibs-test_test_xbd_ver8.xbd https://raw.githubusercontent.com/codelibs/fess-testdata/master/files/docuworks/test_xbd_ver8.xbd
download codelibs-test_test_xbd_ver9.xbd https://raw.githubusercontent.com/codelibs/fess-testdata/master/files/docuworks/test_xbd_ver9.xbd
download codelibs-test_test_xbd_ver10.xbd https://raw.githubusercontent.com/codelibs/fess-testdata/master/files/docuworks/test_xbd_ver10.xbd

mv -- "$scratch"/*.xbd "$destination/"
printf 'Downloaded the XBD corpus to %s\n' "$destination"
