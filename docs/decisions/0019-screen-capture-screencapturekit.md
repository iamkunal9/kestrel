# 0019. Screen capture via ScreenCaptureKit, freeze-then-select native overlay, ImageIO encoding

- **Status:** Accepted (overlay part superseded by 0028)
- **Date:** 2026-12-19

## Context
The capture module (replacing Shottr) needs full and area capture (⇧⌘1/⇧⌘2), copy, save ("PNG · 2x Retina" to `~/Desktop/Captures`), annotate and pin. GPUI's built-in screen capture is SCStream video for screen sharing (lights the indicator continuously) and is being removed in the next GPUI release. `CGWindowListCreateImage`/`CGDisplayCreateImage` are obsoleted in the macOS 15.0 SDK (clang refuses them at a 15.0 target), though they still run on 27.0.1.

Measured (report 04): `objc2-screen-capture-kit` 0.3.2 includes all `SCScreenshotManager` APIs (14.0 filter API, 15.2 `captureImageInRect`, 26.0 `captureScreenshot*`). Full-display first capture 316–580 ms; later 400×300 pt rect 17–44 ms; filter API full display 228–343 ms. RSS 8.5 → 14.5 MB after first capture, 16.5 MB after two. A full display (2940×1912) is ~22 MB BGRA. SCK returns BGRA, matching GPUI's `RenderImage`. ImageIO PNG of that frame: 1.98 MB in 206–404 ms; JPEG q0.85 815 KB in 57–77 ms; HEIC 343 KB but RSS spiked to 78 MB. A combined SCK + ImageIO + Vision objc2 prototype is 321 KB stripped. `writeObjects:[NSImage]` writes eager TIFF (~22 MB for a full display). GPUI windows are always `Titled` and get clamped below the menu bar.

## Decision
Capture with ScreenCaptureKit `SCScreenshotManager` via `objc2-screen-capture-kit` (filter API as the single macOS 14+ path, excluding Kestrel's own windows), starting the capture on hotkey-down. Area selection freezes first: one raw borderless, non-activating `NSPanel` per display at `NSScreenSaverWindowLevel` covering the full screen frame, with the frozen `CGImage` as layer contents and Core Animation layers for dimming, selection, size label and magnifier (~350–450 LOC). Encode with ImageIO `CGImageDestination`, put PNG bytes on the pasteboard as `public.png` (TIFF only lazily via a data provider, plus `public.file-url` when saved), and defer scrolling capture to phase 2.

## Alternatives considered

### Option A — `CGWindowListCreateImage` / `CGDisplayCreateImage`
- **What:** Legacy synchronous capture (166 ms full display).
- **Cons:** Obsoleted in the 15.0 SDK ("Please use ScreenCaptureKit instead"); same TCC prompts; Apple can remove the symbol.
- **Why not:** Not future-safe.

### Option B — `xcap` 0.10.2 / `screenshots` 0.8.10
- **Cons:** xcap's macOS still path calls `CGWindowListCreateImage` and returns RGBA (copy), adds `image`, `scopeguard`, `thiserror`; `screenshots` last released 2024-03-01.
- **Why not:** Linux fallback reference only / unmaintained.

### Option C — `screencapturekit` 12.0.2 (doom-fish)
- **What:** Safe high-level SCK wrapper.
- **Cons:** Builds a Swift bridge in `build.rs` (Swift toolchain + runtime).
- **Why not:** objc2 is thinner and already in GPUI's tree.

### Option D — `/usr/sbin/screencapture`
- **Pros:** Zero code; system selection UI.
- **Cons:** 1.14 s wall, 34 MB RSS per full-screen PNG; no frozen-screen overlay, magnifier or custom flow.
- **Why not:** Emergency fallback only.

### Option E — GPUI window as the overlay; live (non-frozen) selection
- **Cons:** GPUI overlay needs style-mask hacks or `toggle_simple_fullscreen` and a ~22 MB CPU copy plus GPU texture per display. Live selection needs repeated captures (continuous indicator, CPU).
- **Why not:** The raw panel shares the CGImage with zero copies.

### Option F — `image`/`png` crates for encoding
- **What:** +49 KB in isolation, ~0 marginal (GPUI already links `image`).
- **Why not:** No HEIC, no colour-profile/DPI handling, RGBA conversion copy. Fine for Windows/Linux later.

## Consequences
- Good: zero third-party crates beyond objc2 framework bindings; frozen-frame magnifier needs no live captures.
- Bad / tradeoffs: first capture costs 0.3–0.6 s (give cursor feedback immediately; don't pre-warm SCK, which would cost idle RAM and might trigger permission UI). Transient RAM ~22 MB per display, more when uploaded to GPUI for the annotator — release everything on close.
- Risks: macOS 15+ periodically re-asks for Screen Recording (roughly monthly, undocumented); only the Apple-gated `persistent-content-capture` entitlement or MDM avoids it. A hung `SCScreenshotManager` call can leave the privacy indicator stuck — always complete handlers, never capture on a timer. Scrolling capture (phase 2) makes many captures in a row and needs a hard height cap (~128 MB at 1600×20,000 px).

## Revisit when
- Minimum macOS rises to ≥ 15.2 (use `captureImageInRect`) or ≥ 26 (`captureScreenshotWithRect`, HDR, direct file output).
- GPUI exposes window level/style-mask control or offscreen render-to-image.
- objc2 framework crates publish 0.3.3/0.4.
- Apple changes the re-consent cadence or offers an entitlement for screenshot tools; users ask for scrolling capture.

## Sources
- `docs/research/04-screenshot-ocr.md` §1, §2, §3, §5, §8, Risks.
- https://developer.apple.com/documentation/screencapturekit/scscreenshotmanager ; https://developer.apple.com/documentation/coregraphics/cgpreflightscreencaptureaccess() ; https://developer.apple.com/documentation/bundleresources/entitlements/com.apple.developer.persistent-content-capture
- https://9to5mac.com/2024/08/14/macos-sequoia-screen-recording-prompt-monthly/ ; https://www.idownloadblog.com/2024/10/09/macos-sequoia-15-1-macos-screen-recording-prompts-frequency-reduced/ ; https://tinyapps.org/blog/202409180700_disable_sequoia_nag.html ; https://hop.tools/blog/the-screen-recording-permission-that-keeps-coming-back/ ; https://www.lazur.app/blog/screen-recording-keeps-resetting-mac
- https://github.com/CapSoftware/Cap/issues/2339 ; https://developer.apple.com/forums/thread/732962 ; https://docs.crabfleet.ai/screen-recording-indicator.html
- https://machow2.com/easy-ways-take-rolling-screenshot-mac-free/ ; https://www.bitdoze.com/shottr-mac-screenshot-tool/ ; https://www.screensnap.pro/blog/shottr-mac-review ; https://github.com/ctorx/Shottr
