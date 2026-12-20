#!/usr/bin/env bash
# Build a release: signed Kestrel.app zip plus the signed update manifest (ADR-0064).
#
#   scripts/release.sh [--skip-build]
#
# Writes dist/release/: Kestrel-<version>.zip, latest.json, latest.json.sig.
# Upload all three to the GitHub release tagged v<version>; the app reads
# https://github.com/<repo>/releases/latest/download/latest.json.
#
#   KESTREL_REPO         owner/name on GitHub (default iamkunal9/kestrel)
#   KESTREL_RELEASE_URL  base URL of the release assets (default: the GitHub release)
#   KESTREL_UPDATE_KEY   private signing key (default ~/.config/kestrel/update-signing-key.pem)
#   KESTREL_NOTES        one-paragraph release notes for the in-app banner
#   plus everything scripts/bundle.sh reads (signing identity, notary profile).
set -euo pipefail
cd "$(dirname "$0")/.."
KEY=${KESTREL_UPDATE_KEY:-$HOME/.config/kestrel/update-signing-key.pem}
[[ -f $KEY ]] || { echo "missing $KEY (run scripts/update-key.sh)" >&2; exit 1; }

# The key the app embeds must match the key we sign with.
want=$(xxd -p -c 65 crates/kestrel-app/assets/update-public-key.bin)
have=$(openssl ec -in "$KEY" -pubout -outform DER 2>/dev/null | tail -c 65 | xxd -p -c 65)
[[ $want == "$have" ]] || { echo "update-public-key.bin does not match $KEY" >&2; exit 1; }

VERSION=$(awk -F'"' '/^\[workspace.package\]/{f=1} f && /^version/{print $2; exit}' Cargo.toml)
REPO=${KESTREL_REPO:-iamkunal9/kestrel}
BASE=${KESTREL_RELEASE_URL:-https://github.com/$REPO/releases/download/v$VERSION}
OUT=dist/release
ZIP=Kestrel-$VERSION.zip

# The official identity: bundle id dev.kestrel.Kestrel, normal icon, updates on (ADR-0071).
export KESTREL_FLAVOR=release
scripts/bundle.sh "$@"
codesign --verify --strict --deep dist/Kestrel.app
id=$(/usr/libexec/PlistBuddy -c 'Print CFBundleIdentifier' dist/Kestrel.app/Contents/Info.plist)
[[ $id == dev.kestrel.Kestrel ]] || { echo "release bundle has id $id, expected dev.kestrel.Kestrel" >&2; exit 1; }
mkdir -p "$OUT"; rm -f "$OUT"/*
ditto -c -k --keepParent dist/Kestrel.app "$OUT/$ZIP"

SHA=$(shasum -a 256 "$OUT/$ZIP" | cut -d' ' -f1)
SIZE=$(stat -f %z "$OUT/$ZIP")
python3 -I -c 'import json,sys; print(json.dumps({"version":sys.argv[1],"url":sys.argv[2],"sha256":sys.argv[3],"size":int(sys.argv[4]),"notes":sys.argv[5]}, indent=2))' \
  "$VERSION" "$BASE/$ZIP" "$SHA" "$SIZE" "${KESTREL_NOTES:-}" > "$OUT/latest.json"
openssl dgst -sha256 -sign "$KEY" -out "$OUT/latest.json.sig" "$OUT/latest.json"
openssl ec -in "$KEY" -pubout 2>/dev/null | openssl dgst -sha256 -verify /dev/stdin -signature "$OUT/latest.json.sig" "$OUT/latest.json" >/dev/null
echo "release v$VERSION in $OUT:"; ls -l "$OUT"
