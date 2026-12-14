#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-only
set -euo pipefail

platform="$1"
case "$platform" in
  macos-arm64)
    channel=macos
    display=macOS
    arch=arm64
    description="Developer ID-signed and notarized macOS arm64"
    ;;
  linux-x64-appimage)
    channel=linux
    display=Linux
    arch=x64
    description="Linux x64 AppImage"
    ;;
  *)
    echo "Unknown desktop preview platform: $platform" >&2
    exit 2
    ;;
esac

git fetch --force origin +refs/heads/sorane:refs/remotes/origin/sorane
git merge-base --is-ancestor "$EXPECTED_SOURCE_SHA" origin/sorane
(cd package && sha256sum -c SHA256SUMS)
build_name="$(jq -er --arg sha "$EXPECTED_SOURCE_SHA" --arg run "$GITHUB_RUN_ID" --arg repo "$GITHUB_REPOSITORY" '
  select(.source_sha == $sha and .run_id == $run and .repository == $repo) | .build_name | strings
' package/build-info.json)"
[[ "$build_name" =~ ^docs-v([0-9]+\.[0-9]+\.[0-9]+-build[0-9]+)$ ]]
build="${BASH_REMATCH[1]}"
tag="sorane-$channel-v$build"
zip="Docs-$build-$display-$arch.zip"

mkdir release
files=("$zip" build-info.json "$platform.cbom.cdx.json" "$platform.sbom.cdx.json")
case "$platform" in
  macos-arm64)
    cp package/desktop-macos-arm64-ci.zip "release/$zip"
    ;;
  linux-x64-appimage)
    python3 scripts/zip-linux-appimage.py package/desktop-linux-x64-ci.AppImage "release/$zip"
    bundle=desktop-linux-x64-ci.AppImage.intoto.jsonl
    cp "provenance/$bundle" release/
    files+=("$bundle")
    ;;
esac
cp package/build-info.json "package/$platform.sbom.cdx.json" "package/$platform.cbom.cdx.json" release/
(cd release && sha256sum -- "${files[@]}" > SHA256SUMS)
notes="$description build from $EXPECTED_SOURCE_SHA. Build and verification: $GITHUB_SERVER_URL/$GITHUB_REPOSITORY/actions/runs/$GITHUB_RUN_ID"
assets="$(printf '%s\n' SHA256SUMS "${files[@]}" | jq -R . | jq -cs 'sort')"

tag_commit="$(git ls-remote origin "refs/tags/$tag" "refs/tags/$tag^{}" | tail -n 1 | cut -f1)"
if [[ -n "$tag_commit" && "$tag_commit" != "$EXPECTED_SOURCE_SHA" ]]; then
  echo "::error::The preview tag points to a different commit."
  exit 1
fi

# A retry can complete this run's draft or recognize its already published release.
if gh release view "$tag" --json body,isDraft,isPrerelease,targetCommitish,assets > existing.json 2>/dev/null; then
  jq -e --arg notes "$notes" '.isPrerelease and ((.body | rtrimstr("\n")) == $notes)' existing.json >/dev/null
  if jq -e '.isDraft | not' existing.json >/dev/null; then
    test "$tag_commit" = "$EXPECTED_SOURCE_SHA"
    jq -e --argjson expected "$assets" '([.assets[].name] | sort) == $expected' existing.json >/dev/null
    echo "This build's prerelease has already been published."
    exit 0
  fi
  jq -e --arg sha "$EXPECTED_SOURCE_SHA" --argjson expected "$assets" '
    .targetCommitish == $sha and (([.assets[].name] - $expected) | length == 0)
  ' existing.json >/dev/null
else
  gh release create "$tag" --draft --prerelease --latest=false --target "$EXPECTED_SOURCE_SHA" \
    --title "soraneDocs $display $build" --notes "$notes"
fi
gh release upload "$tag" --clobber release/*
gh release edit "$tag" --draft=false --prerelease --latest=false
