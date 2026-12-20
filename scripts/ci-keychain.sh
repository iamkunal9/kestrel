#!/usr/bin/env bash
# Import a signing identity into a throwaway keychain for a CI release (ADR-0069).
#
#   scripts/ci-keychain.sh <identity.p12> <p12-password-file> <keychain-path>
#
# The keychain gets a random password and is unlocked for this job only; bundle.sh is
# pointed at it with KESTREL_KEYCHAIN. Locally it stays off the search list; on CI
# (CI=true) it is added, because codesign needs that there. Delete it with
# `security delete-keychain <keychain-path>` when done.
set -euo pipefail
P12=$1 PASSFILE=$2 KC=$3
KC_PASS=$(openssl rand -hex 24)
security create-keychain -p "$KC_PASS" "$KC"
security set-keychain-settings -lut 3600 "$KC"
security unlock-keychain -p "$KC_PASS" "$KC"
security import "$P12" -k "$KC" -P "$(cat "$PASSFILE")" -f pkcs12 -T /usr/bin/codesign >/dev/null
# Let codesign use the key without a UI prompt (CI has no one to click "Allow"). This
# touches only the throwaway keychain.
security set-key-partition-list -S apple-tool:,apple:,codesign: -s -k "$KC_PASS" "$KC" >/dev/null
# On GitHub's runners codesign only finds identities in keychains on the search list,
# even with --keychain. The runner is discarded after the job; never do this locally.
if [[ ${CI:-} == true ]]; then
  # shellcheck disable=SC2046
  security list-keychains -d user -s "$KC" $(security list-keychains -d user | tr -d '"')
fi
security find-identity -p codesigning "$KC" | grep '"Kestrel Release"'
