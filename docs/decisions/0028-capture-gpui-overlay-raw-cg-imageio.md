# 0028. Capture implementation: GPUI freeze overlay via `configure_overlay`, raw CoreGraphics/ImageIO FFI, BGRA `CapturedImage`

- **Status:** Proposed
- **Date:** 2026-12-19
- **Supersedes:** 0019 (only its "raw `NSPanel` overlay with Core Animation layers" part; ScreenCaptureKit capture and ImageIO encoding stand)

## Context
ADR-0019 picked a raw objc2 `NSPanel` per display with `CALayer` contents for the freeze-then-select overlay (~350–450 LOC of AppKit code), because GPUI windows are `Titled` and get clamped below the menu bar. Since then the shared platform layer gained `configure_overlay(ns_view, display, rect, OverlayLevel)` (ADR-0016 work), which turns any GPUI window borderless at an exact rect above the menu bar and notch. The overlay must match the design system (theme tokens, fonts) like every other surface (ADR-0006).

Measured on this host (MacBook Air, 1470×956 pt, 2940×1912 px, release build with `dev-shaders`):
- Idle (no window ever opened): 11 MB phys_footprint.
- Area overlay showing the frozen full display: 115–137 MB (frozen BGRA copy ~22 MB + GPU texture + SCK session).
- Annotator on a full-display shot: 127–198 MB while open; 28 MB 10 s after closing (1280×720 shot: 24 MB). The remaining ~13–17 MB over idle is GPUI window teardown residue (the popover shows the same, ADR-0012) plus loaded ScreenCaptureKit/ImageIO code.
- Binary size: release `kestrel` 5,026,656 B with the capture module vs 4,839,760 B without (`--no-default-features --features awake,clipboard,voice,dev-shaders`): **+187 KB** for the whole module including `objc2-screen-capture-kit` 0.3.2 and `objc2-vision` 0.3.2 bindings (the only two new crates; `objc2-core-graphics`/`objc2-core-foundation` were already in GPUI's tree, `image` and `regex` are GPUI dependencies too).

## Decision
Build the overlay, annotator, pin and result toast as GPUI windows: the overlay is a `WindowKind::PopUp` per display made borderless at `NSScreenSaverWindowLevel` with `configure_overlay(.., OverlayLevel::Selection)`, drawing the frozen frame with `paint_image` and the scrim/selection/W×H label from theme tokens (`kestrel_ui::theme::capture`). Images cross the platform boundary as a portable `CapturedImage` (premultiplied BGRA, sRGB, top-left origin), which is exactly GPUI's `RenderImage` format, so the frame is moved into GPUI without a conversion. CoreGraphics (bitmap contexts, drawing annotations at export) and ImageIO (encode/decode, DPI metadata) are called through ~30 raw C prototypes in `kestrel-platform/src/macos/capture.rs` instead of `objc2-image-io`. Every surface is created per use and destroyed on close; bitmaps are referenced weakly from element closures and freed explicitly in `close()`.

## Alternatives considered

### Option A — Raw `NSPanel` + Core Animation overlay (ADR-0019)
- **What:** Frozen `CGImage` as `CALayer.contents`, `CAShapeLayer` selection, `CATextLayer` label.
- **Pros:** Zero-copy frozen frame; no GPU texture upload.
- **Cons:** ~400 LOC of AppKit subclassing outside the design system; duplicate event handling; second rendering stack to theme.
- **Why not:** `configure_overlay` removed the reason GPUI was rejected; the extra ~22 MB CPU + texture lives only while selecting and is released on close (measured above).

### Option B — `objc2-image-io` / `objc2-core-graphics` generated bindings for everything
- **What:** Use the generated safe-ish wrappers.
- **Pros:** Typed API.
- **Cons:** Another binding crate (`objc2-image-io`) for ~6 functions; feature-flag sprawl.
- **Why not:** ADR-0003 order: the C API is tiny and stable; raw prototypes cost nothing.

### Option C — Rust `image` crate for PNG/JPEG
- **What:** `image` is already linked by GPUI.
- **Why not:** Same reasons as ADR-0019 Option F (no DPI/colour handling, RGBA conversion); used only to wrap BGRA into GPUI's `RenderImage`.

## Consequences
- Good: one UI stack; overlay matches the design; +187 KB total; nothing allocated while idle.
- Bad / tradeoffs: the frozen frame is copied once into GPUI (BGRA, no swizzle) and uploaded as a texture while selecting. Frozen frames are converted to sRGB at capture time so preview and export match (wide-gamut P3 colours are clamped).
- Risks: GPUI does not fully release a closed window (residue ~13–17 MB, also seen for the popover); `configure_overlay` depends on AppKit style-mask changes GPUI does not expect.

## Revisit when
- GPUI frees closed windows completely, or exposes window level/style-mask control (drop `configure_overlay`).
- Post-close footprint exceeds 25 MB on a release build without `dev-shaders`.
- Users ask for a loupe/magnifier (pixel-exact zoom could favour Option A's layer approach).

## Sources
- `docs/research/04-screenshot-ocr.md` §1, §2, §5, §6, §8.
- Measurements in this ADR: `top -l 1 -pid … -stats mem`, `footprint`, `heap`, `malloc_history` on 2026-12-19.
