#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/../.." && pwd)"
OUT_DIR="${ROOT_DIR}/target/dialect-corpus"
mkdir -p "${OUT_DIR}"

fetch() {
  local name="$1"
  local url="$2"
  local dest="${OUT_DIR}/${name}"
  curl -fsSL --retry 3 --retry-delay 2 "${url}" -o "${dest}.tmp"
  test -s "${dest}.tmp"
  mv "${dest}.tmp" "${dest}"
  echo "Fetched ${dest}"
}

fetch "obsidian-callouts.md" \
  "https://raw.githubusercontent.com/obsidianmd/obsidian-help/master/en/Editing%20and%20formatting/Callouts.md"
fetch "obsidian-internal-links.md" \
  "https://raw.githubusercontent.com/obsidianmd/obsidian-help/master/en/Linking%20notes%20and%20files/Internal%20links.md"
fetch "obsidian-basic-formatting.md" \
  "https://raw.githubusercontent.com/obsidianmd/obsidian-help/master/en/Editing%20and%20formatting/Basic%20formatting%20syntax.md"
fetch "marpit-directives.md" \
  "https://raw.githubusercontent.com/marp-team/marpit/main/docs/directives.md"
fetch "myst-typography.md" \
  "https://raw.githubusercontent.com/executablebooks/MyST-Parser/master/docs/syntax/typography.md"
fetch "myst-admonitions.md" \
  "https://raw.githubusercontent.com/executablebooks/MyST-Parser/master/docs/syntax/admonitions.md"
