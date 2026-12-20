#!/usr/bin/env bash
# Import a signing identity into a throwaway keychain for a CI release (ADR-0069).
#
#   scripts/ci-keychain.sh <identity.p12> <p12-password-file> <keychain-path>
#
# The keychain gets a random password, is unlocked for this job only and is never added
# to the user's search list: bundle.sh is pointed at it with KESTREL_KEYCHAIN. Delete it
# with `security delete-keychain <keychain-path>` when done.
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
security find-identity -p codesigning "$KC" | grep '"Kestrel Release"'
