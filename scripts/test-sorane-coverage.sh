#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-only
set -euo pipefail

repo_root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$repo_root"

export CARGO_LLVM_COV_TARGET_DIR="${CARGO_LLVM_COV_TARGET_DIR:-$repo_root/target/sorane-coverage}"
export CARGO_PROFILE_TEST_DEBUG="${CARGO_PROFILE_TEST_DEBUG:-0}"
report="${1:-target/sorane-coverage.json}"
mkdir -p -- "$(dirname -- "$report")"

packages=(sorane-vc sorane-pki sorane-identity sorane-format-kit sorane-github)
package_args=()
for package in "${packages[@]}"; do
    package_args+=(-p "$package")
done

cargo llvm-cov clean --profraw-only --locked
cargo llvm-cov --locked --no-report "${package_args[@]}"
cargo llvm-cov --locked --no-report \
    -p ibis-formats --test pki \
    -p ibis-pdf --test container_and_signature --test signature_evidence
cargo llvm-cov report --locked "${package_args[@]}" \
    --json --summary-only --output-path "$report"

python3 - "$report" "${packages[@]}" <<'PY' | tee -a "${GITHUB_STEP_SUMMARY:-/dev/null}"
import json
from pathlib import Path
import sys

report = json.loads(Path(sys.argv[1]).read_text())
root = Path.cwd()
files = report["data"][0]["files"]

print("| Rust crate | Covered lines | Measured lines | Line coverage |")
print("| --- | ---: | ---: | ---: |")
for package in sys.argv[2:]:
    source = root / "crates" / package / "src"
    lines = [
        file["summary"]["lines"]
        for file in files
        if Path(file["filename"]).is_relative_to(source)
    ]
    total = sum(line["count"] for line in lines)
    covered = sum(line["covered"] for line in lines)
    if not covered or not total:
        raise SystemExit(f"No executed source lines in the coverage report for {package}")
    print(f"| `{package}` | {covered} | {total} | {covered / total:.2%} |")
PY
