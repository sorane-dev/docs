#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-only
set -euo pipefail

if [[ $# -ne 1 || ! -f "$1/Contents/Info.plist" ]]; then
  echo "Usage: $0 path/to/soraneDocs.app" >&2
  exit 2
fi
app="$1"
: "${MACOS_DEVELOPER_ID_CERT_P12_BASE64:?Set the Developer ID Application certificate and private key}"
: "${MACOS_DEVELOPER_ID_CERT_PASSWORD?Set the PKCS#12 password}"
: "${MACOS_DEVELOPER_ID_PROFILE_BASE64:?Set the Developer ID provisioning profile for dev.sorane.docs}"
: "${ASC_API_KEY_P8_BASE64:?Set the App Store Connect API private key}"
: "${ASC_API_KEY_ID:?Set the App Store Connect API key ID}"
: "${ASC_API_ISSUER_ID:?Set the App Store Connect API issuer ID}"

umask 077
work="$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/docs-notarize.XXXXXXXX")"
keychain="$work/release.keychain-db"
cleanup() {
  security delete-keychain "$keychain" >/dev/null 2>&1 || true
  rm -rf "$work"
}
trap cleanup EXIT

printf '%s' "$MACOS_DEVELOPER_ID_CERT_P12_BASE64" | base64 --decode > "$work/release.p12"
printf '%s' "$MACOS_DEVELOPER_ID_PROFILE_BASE64" | base64 --decode > "$work/Docs.provisionprofile"
printf '%s' "$ASC_API_KEY_P8_BASE64" | base64 --decode > "$work/AuthKey.p8"

keychain_password="$(openssl rand -hex 24)"
security create-keychain -p "$keychain_password" "$keychain"
security unlock-keychain -p "$keychain_password" "$keychain"
security import "$work/release.p12" -k "$keychain" -P "$MACOS_DEVELOPER_ID_CERT_PASSWORD" -T /usr/bin/codesign
# PKCS#12 exports may already carry the intermediate issuers.
security find-certificate -a -Z "$keychain" > "$work/certificates"
for certificate in DeveloperIDCA DeveloperIDG2CA; do
  curl --fail --silent --show-error --retry 2 \
    "https://www.apple.com/certificateauthority/$certificate.cer" -o "$work/$certificate.cer"
  fingerprint="$(shasum -a 256 "$work/$certificate.cer" | awk '{print toupper($1)}')"
  if ! grep -Fxq "SHA-256 hash: $fingerprint" "$work/certificates"; then
    security import "$work/$certificate.cer" -k "$keychain"
  fi
done
security set-key-partition-list -S apple-tool:,apple:,codesign: -s -k "$keychain_password" "$keychain" >/dev/null
security find-identity -v -p codesigning "$keychain" > "$work/identities"
security cms -D -i "$work/Docs.provisionprofile" -o "$work/profile.plist"

# The direct build uses the same webcredentials association as the App Store build.
# Use only a Developer ID signing identity authorized by that app's profile.
identity="$(python3 - "$work" "$app/Contents/Info.plist" <<'PY'
import hashlib
from pathlib import Path
import plistlib
import re
import sys

work, info = map(Path, sys.argv[1:])
bundle_id = plistlib.loads(info.read_bytes())["CFBundleIdentifier"]
profile = plistlib.loads((work / "profile.plist").read_bytes())
entitlements = profile["Entitlements"]
app_id = "B9XQU4JP48.dev.sorane.docs"
team_id, expected_bundle = app_id.split(".", 1)
domain = "webcredentials:docs.sorane.dev"
authorized_domains = entitlements.get("com.apple.developer.associated-domains", [])
if (
    bundle_id != expected_bundle
    or entitlements.get("com.apple.application-identifier") != app_id
    or team_id not in profile.get("TeamIdentifier", [])
    or not {"*", domain}.intersection(authorized_domains)
):
    sys.exit("The Developer ID profile must authorize dev.sorane.docs and its webcredentials domain.")

authorized_certificates = {
    hashlib.sha1(certificate).hexdigest().upper()
    for certificate in profile["DeveloperCertificates"]
}
candidates = re.findall(
    r'^\s*\d+\) ([0-9A-F]{40}) "Developer ID Application: [^"]+ \(' + team_id + r'\)"$',
    (work / "identities").read_text(),
    re.MULTILINE,
)
matching = authorized_certificates.intersection(candidates)
if len(matching) != 1:
    sys.exit("Expected one valid Developer ID Application identity matching the provisioning profile.")

(work / "entitlements.plist").write_bytes(plistlib.dumps({
    "com.apple.application-identifier": app_id,
    "com.apple.developer.team-identifier": team_id,
    "com.apple.developer.associated-domains": [domain],
}))
print(matching.pop())
PY
)"

install -m 644 "$work/Docs.provisionprofile" "$app/Contents/embedded.provisionprofile"
sign=(codesign --force --sign "$identity" --keychain "$keychain" --options runtime --timestamp)
"${sign[@]}" "$app/Contents/MacOS/ibisOfficeUpdater"
"${sign[@]}" --entitlements "$work/entitlements.plist" "$app"
codesign --verify --deep --strict "$app"

ditto -c -k --keepParent "$app" "$work/submission.zip"
notary_auth=(--key "$work/AuthKey.p8" --key-id "$ASC_API_KEY_ID" --issuer "$ASC_API_ISSUER_ID")
notary_exit=0
xcrun notarytool submit "$work/submission.zip" "${notary_auth[@]}" --wait --timeout 25m \
  --output-format json > "$work/notary.json" || notary_exit=$?
notary_status="$(plutil -extract status raw "$work/notary.json" 2>/dev/null || true)"
submission_id="$(plutil -extract id raw "$work/notary.json" 2>/dev/null || true)"
if [[ "$notary_exit" -ne 0 || "$notary_status" != "Accepted" || -z "$submission_id" ]]; then
  echo "Notarization failed (exit $notary_exit, submission ${submission_id:-unknown}, status ${notary_status:-unknown})." >&2
  if [[ -n "$submission_id" ]]; then
    xcrun notarytool log "$submission_id" "${notary_auth[@]}" >&2 || true
  fi
  exit 1
fi
echo "Notarization $submission_id accepted."
xcrun stapler staple "$app"
