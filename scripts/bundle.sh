#!/usr/bin/env bash
# Build the app bundle: release binary, Info.plist, icon, licences, code signature
# (ADR-0022, ADR-0036, ADR-0062).
#
#   scripts/bundle.sh [--skip-build] [--zip] [--dmg]
#
# Builds "dist/Kestrel Dev.app" (bundle id dev.kestrel.Kestrel.dev, DEV icon, its own data
# and Keychain items, no auto-update) so it runs next to the installed Kestrel (ADR-0071).
# KESTREL_FLAVOR=release (set by scripts/release.sh and the release workflow) builds the
# official dist/Kestrel.app instead.
#
#   KESTREL_SIGN_IDENTITY   codesign identity (e.g. "Developer ID Application: …"); default:
#                           the self-signed "Kestrel Dev" identity (scripts/dev-cert.sh), else ad-hoc
#   KESTREL_KEYCHAIN        keychain holding the identity (default: the search list)
#   KESTREL_NOTARY_PROFILE  notarytool keychain profile; notarizes + staples (Developer ID only)
#   CARGO_TARGET_DIR        honored when locating the binary
set -euo pipefail
cd "$(dirname "$0")/.."

BIN=kestrel
if [[ ${KESTREL_FLAVOR:-} == release ]]; then
  APP=Kestrel ID=dev.kestrel.Kestrel ICON=AppIcon
else
  APP="Kestrel Dev" ID=dev.kestrel.Kestrel.dev ICON=AppIcon-dev
  export KESTREL_FLAVOR=dev # compiled in (kestrel_platform::flavor)
fi
DIST=dist OUT="dist/$APP.app"
SKIP_BUILD=0 ZIP=0 DMG=0
for arg in "$@"; do
  case "$arg" in
    --skip-build) SKIP_BUILD=1 ;; --zip) ZIP=1 ;; --dmg) DMG=1 ;;
    *) echo "unknown option: $arg" >&2; exit 2 ;;
  esac
done
warn() { printf '\033[33mwarning:\033[0m %s\n' "$*" >&2; }

VERSION=$(awk -F'"' '/^\[workspace.package\]/{f=1} f && /^version/{print $2; exit}' Cargo.toml)
BUILD=$(git rev-list --count HEAD 2>/dev/null || echo 1)
[[ $(uname -m) == arm64 ]] || warn "v1 ships arm64 only (ADR-0022); building for $(uname -m)"

# Xcode's `metal` precompiles shaders; Command Line Tools need runtime compilation (ADR-0009).
FEATURES=()
if xcrun -f metal >/dev/null 2>&1; then
  FEATURES=(--no-default-features --features "awake,clipboard,capture,voice,launcher")
else
  warn "no Xcode 'metal' tool: keeping dev-shaders (shaders compile at first launch)"
fi

if [[ $SKIP_BUILD == 0 ]]; then
  MACOSX_DEPLOYMENT_TARGET=14.0 cargo build --release -p kestrel-app ${FEATURES[@]+"${FEATURES[@]}"}
fi
TARGET_DIR=${CARGO_TARGET_DIR:-target}
BINARY="$TARGET_DIR/release/$BIN"
[[ -x $BINARY ]] || { echo "missing $BINARY (build first)" >&2; exit 1; }

rm -rf "$OUT"; mkdir -p "$OUT/Contents/MacOS" "$OUT/Contents/Resources"
cp "$BINARY" "$OUT/Contents/MacOS/$BIN"
cp "crates/kestrel-app/assets/$ICON.icns" "$OUT/Contents/Resources/AppIcon.icns"
# Licences ship inside the app (ADR-0062); regenerate the notices with scripts/notices.sh.
[[ -f THIRD_PARTY_NOTICES ]] || { echo "missing THIRD_PARTY_NOTICES (run scripts/notices.sh)" >&2; exit 1; }
mkdir -p "$OUT/Contents/Resources/Licenses"
cp LICENSE THIRD_PARTY_NOTICES crates/kestrel-ui/assets/fonts/*-OFL.txt "$OUT/Contents/Resources/Licenses/"
cat > "$OUT/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleIdentifier</key><string>$ID</string>
  <key>CFBundleName</key><string>$APP</string>
  <key>CFBundleDisplayName</key><string>$APP</string>
  <key>CFBundleExecutable</key><string>$BIN</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
  <key>CFBundleShortVersionString</key><string>$VERSION</string>
  <key>CFBundleVersion</key><string>$BUILD</string>
  <key>CFBundleIconFile</key><string>AppIcon</string>
  <key>LSMinimumSystemVersion</key><string>14.0</string>
  <key>LSUIElement</key><true/>
  <key>LSEnvironment</key><dict><key>MallocSpaceEfficient</key><string>1</string></dict>
  <key>NSAppTransportSecurity</key><dict><key>NSAllowsLocalNetworking</key><true/></dict>
  <key>LSApplicationCategoryType</key><string>public.app-category.utilities</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSMicrophoneUsageDescription</key><string>Kestrel records audio only while you hold the dictation key.</string>
  <key>NSSpeechRecognitionUsageDescription</key><string>Kestrel transcribes your dictation on this Mac.</string>
</dict></plist>
PLIST
plutil -lint -s "$OUT/Contents/Info.plist"

# Stable identity → TCC grants survive rebuilds; ad-hoc changes the cdhash every build.
IDENTITY=${KESTREL_SIGN_IDENTITY:-}
KEYCHAIN=(${KESTREL_KEYCHAIN:+"$KESTREL_KEYCHAIN"})
if [[ -z $IDENTITY ]] && security find-identity -p codesigning ${KEYCHAIN[@]+"${KEYCHAIN[@]}"} 2>/dev/null | grep -q '"Kestrel Dev"'; then
  IDENTITY="Kestrel Dev"
fi
SIGN=(codesign --force --identifier "$ID" ${KEYCHAIN[@]+--keychain "${KEYCHAIN[@]}"})
if [[ -z $IDENTITY ]]; then
  warn "ad-hoc signing: permission grants will NOT persist across rebuilds (run scripts/dev-cert.sh)"
  IDENTITY=-
elif [[ $IDENTITY == "Developer ID Application"* ]]; then
  SIGN+=(--options runtime --timestamp --entitlements scripts/Kestrel.entitlements)
fi
"${SIGN[@]}" --sign "$IDENTITY" "$OUT" || {
  echo "codesign failed; errSecInternalComponent usually means a locked keychain:" >&2
  echo "  security unlock-keychain ${KESTREL_KEYCHAIN:-login.keychain}" >&2
  exit 1
}
codesign --verify --strict "$OUT"
echo "signed $OUT ($IDENTITY), v$VERSION ($BUILD)"

zip_app() { rm -f "$1"; ditto -c -k --keepParent "$OUT" "$1"; echo "wrote $1"; }
if [[ -n ${KESTREL_NOTARY_PROFILE:-} ]]; then
  [[ $IDENTITY == "Developer ID Application"* ]] || { echo "notarization needs a Developer ID identity" >&2; exit 1; }
  zip_app "$DIST/$APP-notarize.zip"
  xcrun notarytool submit "$DIST/$APP-notarize.zip" --keychain-profile "$KESTREL_NOTARY_PROFILE" --wait
  xcrun stapler staple "$OUT"
  rm -f "$DIST/$APP-notarize.zip"
fi
[[ $ZIP == 1 ]] && zip_app "$DIST/$APP-$VERSION.zip"
if [[ $DMG == 1 ]]; then
  STAGE=$(mktemp -d); trap 'rm -rf "$STAGE"' EXIT
  cp -R "$OUT" "$STAGE/"; ln -s /Applications "$STAGE/Applications"
  hdiutil create -quiet -volname "$APP" -srcfolder "$STAGE" -ov -format UDZO "$DIST/$APP-$VERSION.dmg"
  [[ $IDENTITY != - ]] && codesign --force --sign "$IDENTITY" "$DIST/$APP-$VERSION.dmg"
  echo "wrote $DIST/$APP-$VERSION.dmg"
fi
exit 0
