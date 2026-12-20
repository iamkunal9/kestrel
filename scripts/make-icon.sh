#!/usr/bin/env bash
# Regenerate crates/kestrel-app/assets/AppIcon.icns from AppIcon.svg (ADR-0036) and
# AppIcon-dev.icns from AppIcon-dev.svg (dev builds, ADR-0071).
# The .icns is committed, so normal builds never need this script.
set -euo pipefail
cd "$(dirname "$0")/.."
TMP=$(mktemp -d); trap 'rm -rf "$TMP"' EXIT

# NSImage renders SVG natively on macOS 14+ and keeps the transparent corners
# (qlmanage thumbnails add a white background).
cat > "$TMP/render.swift" <<'SWIFT'
import AppKit
let a = CommandLine.arguments
guard let img = NSImage(contentsOfFile: a[1]) else { fatalError("cannot read \(a[1])") }
let rep = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: 1024, pixelsHigh: 1024,
    bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
    colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
NSGraphicsContext.saveGraphicsState()
NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: rep)
img.draw(in: NSRect(x: 0, y: 0, width: 1024, height: 1024))
NSGraphicsContext.restoreGraphicsState()
try! rep.representation(using: .png, properties: [:])!.write(to: URL(fileURLWithPath: a[2]))
SWIFT
for NAME in AppIcon AppIcon-dev; do
SRC=crates/kestrel-app/assets/$NAME.svg
OUT=crates/kestrel-app/assets/$NAME.icns
rm -rf "$TMP/AppIcon.iconset"
swift "$TMP/render.swift" "$SRC" "$TMP/icon_1024.png"

SET="$TMP/AppIcon.iconset"; mkdir "$SET"
for s in 16 32 128 256 512; do
  sips -z $s $s "$TMP/icon_1024.png" --out "$SET/icon_${s}x${s}.png" >/dev/null
  d=$((s * 2))
  sips -z $d $d "$TMP/icon_1024.png" --out "$SET/icon_${s}x${s}@2x.png" >/dev/null
done
iconutil -c icns "$SET" -o "$OUT"
echo "wrote $OUT ($(wc -c <"$OUT" | tr -d ' ') bytes)"
done
