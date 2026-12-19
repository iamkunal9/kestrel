# 04 — Screenshot capture, region selection, OCR/QR, annotation, encoding

Research date: 2026-12-19. Host: macOS 27.0.1 (Darwin 27.0.0), Apple Silicon, built-in Liquid Retina display (2940×1912 px backing, scale 2.0), rustc 1.100, CommandLineTools SDK `MacOSX27.0.sdk`.

**Evidence labels**
- **[M]** = measured on this host today. Swift and C micro-benchmarks are in `/tmp/kres/bench/`. A Rust objc2 prototype is in `/tmp/kres/rs/`, built with `opt-level="s"`, LTO, strip and `panic=abort`. Timings come from 1–3 runs, so read them as orders of magnitude, not benchmarks.
- **[R]** = read from a source (link given).
- **[J]** = judgement or estimate.

Design inputs reviewed:
- `design/stitch/DESIGN.md`
- `renders/KestrelShotAnnotator.png`: the toolbar has Arrow / Box / Redact / OCR, a "1280×720 · 240 KB" size readout, Pin and Copy ⌘C, an "Auto-Redacted" badge, and an `sk_live_•••` key masked in the image.
- The settings screen `quipbar-settings-screenshots`:
  - Shortcuts: ⇧⌘1 Full, ⇧⌘2 Area, ⇧⌘S Scrolling, ^⌥⌘O "Recognize Text / QR (VisionKit)".
  - After-capture actions: Open Annotator / Pin Floating / Silent Copy.
  - Format: "PNG · 2x Retina". Save folder: `~/Desktop/Captures`.
- The Shottr menu (from reference screenshots of Amphetamine, Shottr and Wispr Flow menus, not redistributed): Capture Screen ⇧⌘1, Capture Area ⇧⌘2, Scrolling Capture, Recognize Text/QR ^⌥⌘O.

> Note for design: the settings copy says "VisionKit OCR". The recommended path is the **Vision** framework (`VNRecognizeTextRequest`), not VisionKit. VisionKit's `ImageAnalyzer` is Swift-only (see §4). The label should read "Vision OCR", or just "OCR".

---

## Summary table

| Need | Choice | Version / last release (or LOC) | Size / RAM impact |
|---|---|---|---|
| Screen capture | ScreenCaptureKit `SCScreenshotManager` via `objc2-screen-capture-kit`. Use `captureImageWithFilter:configuration:` (macOS 14+). Use `captureImageInRect:` (15.2+) for one-off rects. | `objc2-screen-capture-kit` 0.3.2, released 2025-10-04 (objc2 repo last commit 2026-12-10, "Update to Xcode 27.2"). 0.3.2 already includes the macOS 26 `SCScreenshotConfiguration`. | Whole prototype binary is **321 KB** (SCK + ImageIO + Vision) [M]. Full-display capture holds about 22 MB of BGRA while alive. Process RSS after capture: **16 MB** [M]. |
| Region overlay | Raw `NSPanel` per display via objc2 (borderless, non-activating, level ≥ `NSScreenSaverWindowLevel`). The frozen `CGImage` goes into `CALayer.contents`. Selection, magnifier and labels use `CAShapeLayer`/`CATextLayer`. GPUI-window alternative noted in §2. | hand-rolled ~350–450 LOC [J] | No CPU copy of the frozen frame (the layer shares the CGImage). Released when the panel closes. |
| Scrolling capture | Phase 2. Repeated SCK rect captures plus a row-hash overlap stitcher. Manual scroll first; auto-scroll via `CGEventCreateScrollWheelEvent` later (needs Accessibility). | hand-rolled ~250 LOC (stitcher ~120) [J] | Transient: the strip buffer (for example 1600 px × 20 000 px × 4 B ≈ 128 MB at the 20k cap). Must use a hard height cap. |
| OCR | Vision `VNRecognizeTextRequest` via `objc2-vision`. Run it in a **short-lived helper process** (same binary, `--ocr-worker`). | `objc2-vision` 0.3.2 (2025-10-04) | Vision retains **~27 MB** of footprint after OCR even after the autorelease pool drains, and RSS peaks at 60–120 MB [M]. That breaks the 25 MB idle goal in-process, which is why OCR goes in a helper. |
| QR / barcodes | `VNDetectBarcodesRequest` (same helper) | same crate | ~1 s cold, **7–8 ms** warm [M] |
| Encode / save | ImageIO `CGImageDestination` (PNG/JPEG/HEIC) via `objc2-image-io` | `objc2-image-io` 0.3.2 (2025-10-04) | 0 added third-party deps. PNG 2940×1912: 0.2–0.4 s, 1.98 MB [M]. |
| Clipboard | `NSPasteboard clearContents` + `setData:forType:` with `public.png` (optionally TIFF, provided lazily) | `objc2-app-kit` 0.3.2 | negligible |
| Annotator UI | GPUI window: `img()`/`paint_image` for the bitmap, `PathBuilder` + `paint_path` (stroke/fill) for arrows and boxes, text elements for labels | GPUI (`gpui` 0.3.0 on crates.io, 2026-12-09; repo commit 2026-12-19) | Each displayed image is held twice: once in CPU memory (BGRA) and once as a GPU atlas texture. Call `window.drop_image()` on close. |
| Redact (pixelate/blur) | CPU pixelate in Rust (~40 LOC) for live preview and export. Optional CoreImage `CIGaussianBlur` for "blur" style at export. | hand-rolled ~40 LOC; `objc2-core-image` 0.3.2 if blur is wanted | CIPixellate 800×400: 29 ms warm / 139 ms cold. CIGaussianBlur: 35 ms warm / 1.06 s cold [M]. |
| Export compositing | CoreGraphics `CGBitmapContext`: draw the base CGImage, then replay the annotation ops as CG paths and text | hand-rolled ~200 LOC [J] | one output-sized bitmap, transient |
| PII auto-blur | `regex` crate (already a non-optional dependency of GPUI, so **zero marginal deps**) over OCR lines. Map Vision normalized bounding boxes to pixel rects. | `regex` 1.13.2 (2026-11-18) | ~0 marginal binary (already linked by GPUI) [R: gpui 0.3.0 dependency list] |
| Pin floating | GPUI window `WindowKind::Floating` or `PopUp`, `titlebar: None`, `start_window_move()` on mouse-down, Esc key action closes it | GPUI built-in | one image texture per pin |
| Windows / Linux (later) | Win: `windows-capture` (Windows.Graphics.Capture) + `Windows.Media.Ocr`. Linux: `ashpd` Screenshot portal + `ocrs`/tesseract (optional). | `windows-capture` 2.0.1 (2026-08-08); `ashpd` 0.14.3 (2026-11-21); `ocrs` 0.14.0 (2026-11-08, last commit 2026-12-13) | behind a `Capture`/`Ocr` platform trait |

Binary-size data points [M]:
- objc2 prototype using SCK capture, ImageIO PNG encode and Vision OCR: **321,392 B** stripped.
- Adding `image` 0.25 with only the `png` feature: **370,560 B** (+49 KB, +21 crates in the tree: 50 vs 29 `cargo tree` lines).

Caveat: GPUI 0.3.0 already depends on `image` ^0.25.1 with many codecs plus `rayon`, `resvg` and `regex` (see the [crates.io dependency list](https://crates.io/api/v1/crates/gpui/0.3.0/dependencies) and the local `gpui-pre-0.3.14/Cargo.toml`). Those crates are therefore in Kestrel's binary regardless, and "avoid image crates" saves little binary size. ImageIO is still preferred for **HEIC**, for colour-profile and DPI metadata, and because it accepts `CGImage` directly with no BGRA→RGBA conversion.

---

## 1. Capture API

### Recommended: ScreenCaptureKit `SCScreenshotManager` via `objc2-screen-capture-kit` 0.3.2

API availability, checked in SDK headers `MacOSX27.0.sdk/.../ScreenCaptureKit.framework/Headers/SCScreenshotManager.h` [R/M]:

| Method | Availability |
|---|---|
| `+captureImageWithFilter:configuration:completionHandler:` | macOS 14.0 |
| `+captureSampleBufferWithFilter:...` | macOS 14.0 |
| `+captureImageInRect:completionHandler:` | macOS **15.2** |
| `+captureScreenshotWithFilter:configuration:` and `+captureScreenshotWithRect:configuration:` (`SCScreenshotConfiguration`, `SCScreenshotOutput` with `sdrImage`/`hdrImage`, direct `fileURL` output, `contentType`) | macOS **26.0** |

All of these are present in `objc2-screen-capture-kit` 0.3.2 (`src/generated/SCScreenshotManager.rs`) [M].

**Measured latency** (Swift calling the same frameworks; Rust prototype in brackets) [M]:

| Call | Latency |
|---|---|
| `captureImageInRect` full display (first call in process) | 316–580 ms → 2940×1912 |
| `captureImageInRect` 400×300 pt (subsequent call) | 17–44 ms → 800×600 px (auto 2× Retina) |
| Rust prototype, 800×500 pt cold | 89–352 ms → 1600×1000 |
| `SCShareableContent` fetch | 41–52 ms |
| `captureImageWithFilter` full display, with `width = contentRect.width * pointPixelScale` | 228–343 ms |
| `captureScreenshotWithRect` (macOS 26) full display | 120–297 ms |

RSS goes from 8.5 MB at start to 14.5 MB after the first capture and 16.5 MB after two full captures [M].

**Implication:** the first capture costs a few hundred ms (replayd/SCK session spin-up). For an area capture that "freezes" the screen, start the capture *on hotkey down* and show the overlay as soon as the image arrives. Shottr has the same visible delay. Pre-warming by calling `SCShareableContent` at launch would cost idle RAM and might trigger permission UI, so don't. [J]

**Retina / multi-display:**
- `SCShareableContent.info(for: filter)` gives `contentRect` (points) and `pointPixelScale`. Set `SCStreamConfiguration.width/height = points × scale` to get native pixels. Measured scale = 2.0 [M].
- Build one `SCContentFilter(display:excludingApplications:[Kestrel])` per `SCDisplay`. This excludes Kestrel's own pins and popovers from captures.
- `captureImageInRect` uses global display coordinates (top-left origin, points). NSScreen frames use a bottom-left origin, so flip Y against the primary screen height.
- SCK returns BGRA (`kCVPixelFormatType_32BGRA`), which matches GPUI's `RenderImage` "BGRA format" (`gpui-pre-0.3.14/src/assets.rs:42`) [M]. Bytes can be handed over without swizzling.

**Deployment target:** use the filter API as the single code path for macOS 14+. If the app's minimum is ≥ 15.2, `captureImageInRect` is a simpler shortcut for "capture this rect".

Compact objc2 sketch (compiled and ran on this host, `/tmp/kres/rs/src/main.rs`) [M]:

```rust
// Cargo features: objc2-screen-capture-kit = { default-features=false,
//   features=["std","block2","objc2-core-graphics","objc2-core-foundation","SCScreenshotManager"] }
fn capture_rect(r: CGRect) -> Option<CFRetained<CGImage>> {
    let (tx, rx) = std::sync::mpsc::channel();
    let block = RcBlock::new(move |img: *mut CGImage, _e: *mut NSError| {
        let _ = tx.send(unsafe { img.as_ref() }.map(|i| i.retain())); // retain +0 image
    });
    unsafe { SCScreenshotManager::captureImageInRect_completionHandler(r, Some(&block)) };
    rx.recv().ok().flatten() // in the app: deliver to the GPUI foreground executor instead of blocking
}
```

### Permissions (Screen Recording / TCC)

- Preflight with `CGPreflightScreenCaptureAccess()` and prompt with `CGRequestScreenCaptureAccess()` (macOS 10.15+) [R: [Apple docs](https://developer.apple.com/documentation/coregraphics/cgpreflightscreencaptureaccess())]. The app must be a signed `.app` with a stable bundle ID. Re-signing with a different identity resets the grant.
- **Periodic re-consent (macOS 15+):** Sequoia introduced a dialog: "*[App] is requesting to bypass the system private window picker and directly access your screen and audio*".
  - Sequoia betas showed it weekly and after every reboot. 15.0 changed this to **monthly** [R: [9to5Mac](https://9to5mac.com/2024/08/14/macos-sequoia-screen-recording-prompt-monthly/)], and 15.1 reduced it further for regularly used apps [R: [iDownloadBlog](https://www.idownloadblog.com/2024/10/09/macos-sequoia-15-1-macos-screen-recording-prompts-frequency-reduced/)].
  - Developer reports say **`SCScreenshotManager` and `SCShareableContent` do trigger it**. Only the `SCContentSharingPicker` path is exempt [R: [tinyapps](https://tinyapps.org/blog/202409180700_disable_sequoia_nag.html), [hop.tools](https://hop.tools/blog/the-screen-recording-permission-that-keeps-coming-back/)].
  - On macOS 26 the "Allow For One Month" button reportedly disappeared, but the roughly monthly expiry remains. Apple has never documented the cadence [R: hop.tools; [lazur.app](https://www.lazur.app/blog/screen-recording-keeps-resetting-mac)]. Approvals are stored in `~/Library/Group Containers/group.com.apple.replayd/ScreenCaptureApprovals.plist` [R].
  - The only exemptions are the `com.apple.developer.persistent-content-capture` entitlement, which is for VNC apps only, macOS 14.4+, and Apple-gated [R: [Apple docs](https://developer.apple.com/documentation/bundleresources/entitlements/com.apple.developer.persistent-content-capture)], and MDM-managed PPPC. **Kestrel should expect the monthly prompt.** UX: show a one-line explainer in Settings ("macOS re-asks about once a month").
- **Privacy indicator:** developer reports say `SCScreenshotManager` one-shots *do* light the screen-recording indicator in the menu bar (purple on Sonoma/Sequoia; Crabfleet reports blue on Tahoe). Normally it is brief. However, an `SCScreenshotManager` call left pending/hung kept the indicator stuck until replayd was killed [R: [Cap issue #2339](https://github.com/CapSoftware/Cap/issues/2339)]. Rewind reported per-window purple title-bar badges on periodic captures [R: [Apple forum 732962](https://developer.apple.com/forums/thread/732962)]. No official doc covers one-shot indicator duration. **I did not verify the indicator visually here.**
  - Mitigation [J]: always complete the completion handler. Never fire captures on a timer. Scrolling capture is the riskiest feature here because it makes many captures in a row.

### Alternatives considered

| Option | Pros | Cons / why not |
|---|---|---|
| `CGWindowListCreateImage` / `CGDisplayCreateImage` | Synchronous, simple, 166 ms full display [M] | **Obsoleted in the macOS 15.0 SDK**: `SCREEN_CAPTURE_OBSOLETE(10.5,14.0,15.0)`, "Please use ScreenCaptureKit instead" (`CGWindow.h:271-283`, `CGDirectDisplay.h:383`) [M]. Clang refuses to compile it with a 15.0 deployment target [M]. It **still works at runtime on macOS 27.0.1** when built for a 13.0 target [M], and Rust bindings bypass the availability attribute. It also triggers the same TCC prompts [R: macOS 15 beta release notes, via tinyapps]. Apple can remove the symbol at any time. Not recommended. |
| `xcap` 0.10.2 (released **2026-12-19**, very active) | Cross-platform (X11/Wayland/Windows/macOS); lists monitors and windows | Its macOS still-image path calls **`CGWindowListCreateImage`** (`xcap-0.10.2/src/macos/capture.rs:15`) [M]. Returns `image::RgbaImage`, so it requires a BGRA→RGBA copy. Adds `image`(png), `scopeguard`, `thiserror`, etc. Useful as a Linux fallback reference only. |
| `screenshots` 0.8.10 | Small API | Last release **2024-03-01**, unmaintained (succeeded by xcap). Rejected. |
| `screencapturekit` 12.0.2 (2026-12-10, doom-fish) | Safe high-level SCK API, active | Builds a **Swift bridge** (`swift-bridge/` dir, `build.rs` compiles Swift). That adds a Swift toolchain build dependency and the Swift runtime. objc2 is thinner and already in GPUI's tree. Rejected for "few deps". |
| `/usr/sbin/screencapture` (`-i`, `-c`, `-R x,y,w,h`, `-D display`, `-x`, `-t png\|jpg\|heic`, `-U`) | Zero code; system UI for selection, window pick and Space-bar toggle | Full-screen PNG took **1.14 s wall, 34 MB RSS** (separate process) [M]. No magnifier or custom overlay, no frozen-screen annotate flow, a file or clipboard round-trip, and spawn latency. TCC attribution goes to the responsible app, so the prompt still happens [J]. **Keep as an emergency fallback only**, for example if SCK errors. |
| GPUI's own `screen-capture` feature | Already in GPUI | On macOS it is SCStream-based *video* capture for screen sharing (`gpui-pre-macos-0.3.14/src/screen_capture.rs`), so it lights the indicator continuously. It uses `zed-scap` on Linux/Windows. Wrong tool for stills. |

---

## 2. Area selection overlay

### Recommended: freeze-first, raw `NSPanel` overlay per display (objc2), GPUI not involved

Flow (like Shottr):
1. Hotkey.
2. Capture every display in parallel (filter API, excluding own app).
3. Open one borderless overlay panel per `NSScreen`, showing that display's frozen `CGImage`.
4. The user drags.
5. Crop the selected rect from the frozen image with `CGImageCreateWithImageInRect` (zero copy).
6. Close the panels and drop the full-display images.
7. Hand the crop to the annotator, pin, or silent copy.

Why freeze-first [J]:
- WYSIWYG: menus and hover states stay as they were when the hotkey was pressed.
- The magnifier can read pixels from the in-memory image instead of doing live captures, which would show the privacy indicator, cost CPU and be slow.
- OCR and QR "Recognize Text" can reuse the same overlay.

Panel recipe [R: AppKit; J]:
- `NSPanel` with `styleMask = Borderless | NonactivatingPanel` and `frame = screen.frame`, the *full* frame and not `visibleFrame`. This includes the menu-bar strip and the notch area.
- Borderless windows are not pushed below the menu bar by `constrainFrameRect:toScreen:`; titled windows are.
- `level = NSScreenSaverWindowLevel` (1000). That is above `NSMainMenuWindowLevel` (24), `NSStatusWindowLevel` (25) and `NSPopUpMenuWindowLevel` (101), so it also covers open menus and the Dock.
- `collectionBehavior = CanJoinAllSpaces | FullScreenAuxiliary | Stationary | IgnoresCycle`, so it shows over full-screen apps and on the current Space. Use `setHidesOnDeactivate:NO`.
- On notched MacBooks the notch is simply missing pixels inside `screen.frame`. `NSScreen.safeAreaInsets.top` and `auxiliaryTopLeftArea`/`auxiliaryTopRightArea` (macOS 12+) tell you where it is. Draw nothing important there, but let selection run through it.
- Content view is layer-backed: `layer.contents = frozenCGImage`, which shares memory with the image and avoids a GPU re-upload in our code.
- Dim the area outside the selection with a `CAShapeLayer` using an even-odd fill rule.
- The selection border is a `CAShapeLayer`.
- The W×H label is a `CATextLayer` showing pixel size (`rect × backingScaleFactor`).
- Magnifier: a `CALayer` with `contents = same CGImage`, `contentsRect` = the small normalized rect around the cursor, `magnificationFilter = kCAFilterNearest`, and a crosshair grid on top. Cost: zero bitmap copies.
- Cursor: `NSCursor.crosshairCursor`. Track mouse with `NSTrackingArea`.
- Escape: override `keyDown:` and `cancelOperation:`. A non-activating panel must `makeKeyWindow` and return `canBecomeKeyWindow = YES`. Alternatively, install a local `NSEvent` monitor for Esc and Return.
- Multi-display: one panel per screen. A drag that crosses screens can be limited to one screen (Shottr behaves this way).
- Spaces and secondary monitors in mirror mode: iterate `NSScreen.screens` and match `CGDirectDisplayID` via `deviceDescription["NSScreenNumber"]` to `SCDisplay.displayID`.

Estimated ~350–450 LOC of objc2 code (panel subclass via `define_class!`, view and layers, event handling) [J].

### Alternative: GPUI window as overlay

What GPUI already provides [M from source, `gpui-pre-0.3.14` / `gpui-pre-macos-0.3.14`]:
- `WindowKind::PopUp` → `NSPanel` at `NSPopUpWindowLevel` (101), with `CanJoinAllSpaces | FullScreenAuxiliary` (`window.rs:1311-1320`).
- `WindowBackgroundAppearance::Transparent`.
- `display_id` in `WindowOptions`.
- `CursorStyle::Crosshair`.
- `toggle_simple_fullscreen()`, which sets `NSWindowStyleMask::Borderless` and `frame = screen_frame` (`window.rs:620-640`).

Problems:
- With `titlebar: None`, GPUI still creates the window as `Titled | FullSizeContentView` (`window.rs:1088`), so it gets constrained below the menu bar. Covering the menu bar needs either `toggle_simple_fullscreen()` or post-hoc objc2 calls through `HasWindowHandle` (`setStyleMask:Borderless`, `setFrame:`, `setLevel:1000`).
- `simple_fullscreen` also sets auto-hide Dock and menu-bar presentation options for the app.
- The frozen frame must be uploaded as a GPUI `RenderImage`, which means a ~22 MB CPU copy plus a GPU atlas texture per display.

Use the GPUI overlay only if the design needs GPUI-styled chrome on the overlay. Otherwise the raw panel is leaner and avoids GPUI window-level quirks.

### Live (non-frozen) selection

Rejected as the default:
- The magnifier would need repeated captures (SCStream), which means a continuous privacy indicator and CPU use.
- Content changes under the cursor.

`screencapture -i` covers that mode for free if ever wanted.

---

## 3. Scrolling capture

How others do it [R]:
- **Shottr:** the user selects an area. In automatic mode Shottr synthesizes scrolling and grabs frames. Manual mode is also offered, and so is scrolling up.
  - It needs **Accessibility** permission for the auto-scroll.
  - Captures default to 20,000 px tall, with a 200,000 px max.
  - It removes sticky headers.
  - It is known to mis-stitch on lazy-loading pages.

  Sources: [machow2](https://machow2.com/easy-ways-take-rolling-screenshot-mac-free/), [bitdoze](https://www.bitdoze.com/shottr-mac-screenshot-tool/), [screensnap review](https://www.screensnap.pro/blog/shottr-mac-review).
- **Windows clone `ctorx/Shottr`:** manual mode grabs frames when the region changes. Auto mode moves the mouse over the area and turns the wheel until the content stops moving. It keeps the fixed header and footer once and caps output at 15,000 px [R: [GitHub](https://github.com/ctorx/Shottr)].
- **CleanShot X:** also auto-scroll plus stitch. No public algorithm details [R: none].

Lean algorithm [J], about 120 LOC for the stitcher and ~250 LOC total with the capture loop:
1. Frame source: `captureImageInRect(selection)` every ~80–120 ms while the user scrolls (manual). Skip frames whose row hashes equal the previous frame's.
2. Per frame, compute a **row hash** for each pixel row: a 64-bit FNV or xxhash-style hash over the BGRA bytes, ignoring a few px of left and right margin to skip scrollbars. Cost is one pass, O(w·h).
3. **Fixed header and footer detection:** count leading and trailing rows whose hash is identical between frame N-1 and N. Treat them as static and exclude them from matching. Emit the header once at the top and the footer once at the end.
4. **Overlap search:** find offset `d` (1..h_body) maximizing the run where `hashes_prev[i + d] == hashes_cur[i]` for the body rows. Score = matched rows. Require ≥ 30% of the body to match and the longest exact run to be ≥ 24 rows. Otherwise reject the frame (the user scrolled too fast) and show a "scroll slower" hint. A naïve search is O(h²) on u64 compares: about 1000² = 10⁶ compares, which is under 1 ms. Faster options: a hash map from row hash to positions, or Rabin–Karp over a block of 16 rows.
5. Append the `d` new rows to an output buffer (`Vec<u8>` BGRA, width fixed) and enforce a hard cap (for example 20 000 px).
6. On finish, build a `CGImage` from the buffer and hand it to the annotator.

Optional auto-scroll mode:
- Post `CGEventCreateScrollWheelEvent2(kCGScrollEventUnitPixel, ±n)` at the cursor location. This needs **Accessibility** (`AXIsProcessTrustedWithOptions`), which is a second TCC permission.
- Stop when two consecutive frames are identical.

Risks:
- Many captures in a row, so the privacy indicator stays lit for the duration.
- Large memory spike (about 128 MB at 1600 px × 20 000 px).
- Lazy-loading or animated pages.
- Retina-scale rounding with fractional scroll positions.

**Phase: defer to phase 2 or 3.** MVP ships full and area capture, OCR/QR, annotate, pin and copy.

---

## 4. OCR & QR

### Recommended: Vision `VNRecognizeTextRequest` + `VNDetectBarcodesRequest` via `objc2-vision` 0.3.2, in a helper process

Availability [R: Apple doc JSON, `interfaceLanguage` includes `occ` = ObjC-callable]:

| API | macOS | ObjC-callable from Rust? |
|---|---|---|
| `VNRecognizeTextRequest` | 10.15 | yes |
| `VNRecognizeTextRequestRevision3` | 13.0 | yes |
| `VNDetectBarcodesRequest` | 10.13 | yes |
| `RecognizeTextRequest`, `DetectBarcodesRequest` (new Swift API) | 15.0 | **no, Swift-only** |
| `RecognizeDocumentsRequest` | 26.0 | **no, Swift-only** (Swift struct) |
| VisionKit `ImageAnalyzer` (Live Text) | 13.0 | **no, Swift-only** |

The Swift-only APIs are not callable from Rust without a Swift shim. A shim adds swiftc to the build and the Swift runtime (about 0 extra on macOS since the runtime is in the OS, but it needs `swift-bridge`/`swift-rs` build plumbing). It is not worth it for MVP.

Accurate-mode languages: **33** on this host, including `en-US, fr-FR, de-DE, es-ES, pt-BR, zh-Hans/Hant, yue, ko-KR, ja-JP, ru-RU, uk-UA, th-TH, vi-VT, ar-SA, tr-TR, …, hi-IN, mr-IN` (`supportedRecognitionLanguages`) [M]. Set `automaticallyDetectsLanguage = YES` (macOS 13+), or set `recognitionLanguages` from user settings.

Measured on this host, full display 2940×1912 unless noted [M]:

| Request | Cold (first in process) | Warm | Notes |
|---|---|---|---|
| fast | 0.2–1.6 s | **103–147 ms** | 96 lines |
| accurate (rev 3, default) | **25–57 s, or fails** with `CRImageReaderError.e5rtError(... 13)` | 106–232 ms once loaded | see risk below |
| accurate rev 2 (`VNRecognizeTextRequestRevision2`) | 2.0 s | 115–134 ms | 65 lines |
| accurate on 1200×700 crop | — | 9–182 ms | |
| barcodes (QR) on 248×248 QR | 981 ms | **7–8 ms** | payload decoded correctly |
| barcodes on full display (no codes) | 1.26–1.68 s | — | |

Memory [M]:
- Footprint went from 1.8 MB to **60–65 MB** during OCR.
- After the autorelease pool drained and 3 s passed, it was **29.3 MB**: Vision keeps model caches resident.
- RSS peaked at 110–137 MB in the combined benchmark.

**This is the key finding:** running Vision inside the menu-bar process permanently breaks the < 25 MB idle goal. Recommended:
- Run OCR in a **helper subprocess**: the same binary with `kestrel --ocr-worker`, spawned via `std::process::Command`.
- Send the image as PNG bytes over stdin (or a temp file path). The worker returns JSON lines `{text, conf, bbox}` and `{qr: payload, bbox}`.
- Keep the worker alive about 30–60 s after the last request so back-to-back OCRs are warm, then let it exit so the OS reclaims everything.
- Cost: a cold model load (0.2–2 s) on the first OCR after idle. That is acceptable for a ^⌥⌘O action. Show a spinner.

**Risk: accurate rev 3 failing with an e5rt (Espresso/ANE) error after ~25 s** happened on this host from both Swift and Rust unsigned CLI binaries. In one run it then succeeded after a fast-mode request.
- Likely cause [J]: the sandboxed or unsigned execution environment could not write or compile the model cache.
- Mitigations:
  - Validate inside the signed `.app` early in phase 1.
  - Implement a fallback chain: accurate (latest revision) → on error, accurate rev 2 → fast.
  - Wrap with a 5 s timeout in the worker. The kill-and-respawn helper design makes the timeout safe.

Coordinates:
- Vision bounding boxes are **normalized with a bottom-left origin**. Pixel rect: `x = bb.x·W`, `y = (1 − bb.y − bb.h)·H`, `w = bb.w·W`, `h = bb.h·H`.
- For sub-line spans (an API key inside a line), use `VNRecognizedText.boundingBoxForRange:error:`.

Sketch (compiles; feature list as in `/tmp/kres/rs/Cargo.toml`) [M]:

```rust
let req = VNRecognizeTextRequest::new();
req.setRecognitionLevel(VNRequestTextRecognitionLevel::Accurate);
let handler = VNImageRequestHandler::initWithCGImage_options(
    VNImageRequestHandler::alloc(), &cg_image, &NSDictionary::new());
let reqs = NSArray::from_retained_slice(&[Retained::into_super(Retained::into_super(req.clone()))]);
handler.performRequests_error(&reqs)?;                // synchronous; run on the worker thread
for obs in req.results().unwrap_or_default().iter() {   // VNRecognizedTextObservation
    let top = obs.topCandidates(1).firstObject();      // VNRecognizedText: .string(), .confidence()
    let bb  = obs.boundingBox();                       // normalized, bottom-left origin
}
```

Alternatives:
- VisionKit `ImageAnalyzer` / Live Text overlay: Swift-only, needs an NSView host. Rejected.
- `RecognizeDocumentsRequest` (26): Swift-only, and document structure is not needed. Revisit if a Swift shim is ever added.
- `ocrs`: Latin only, downloads models of a few MB at runtime, and the CPU model is heavier than Vision. Linux only.
- Tesseract: system library, poor on UI text. Linux optional.

---

## 5. Encoding / saving / clipboard

### Recommended: ImageIO `CGImageDestination` via `objc2-image-io` 0.3.2

Measured on a 2940×1912 full-display image [M, Swift]:

| Format | Size | Time | RSS after |
|---|---|---|---|
| PNG | 1.98 MB | 206–404 ms | 41 MB |
| JPEG q0.85 | 815 KB | 57–77 ms | 42 MB |
| HEIC q0.85 | 343 KB | 298–374 ms | **78 MB** (HEVC encoder spike) |

Rust prototype, PNG 1600×1000: 827–867 KB in 41–81 ms [M].

- Benefits: zero third-party deps, takes `CGImage` directly (no BGRA→RGBA conversion), writes DPI metadata, and preserves the display colour profile from SCK.
- "2x Retina" vs "1x" setting: for 1x, scale with `CGContextDrawImage` into a half-size bitmap before encoding.
- To keep the size readout ("1280×720 · 240 KB") cheap, compute it lazily.
- Run encoding on a background thread.

Sketch (compiled) [M]:

```rust
let data = CFMutableData::new(None, 0).unwrap();
let dst = CGImageDestination::with_data(&data, &CFString::from_static_str("public.png"), 1, None).unwrap();
dst.add_image(&img, None);   // options dict: kCGImageDestinationLossyCompressionQuality for jpeg/heic
assert!(dst.finalize());
let bytes = unsafe { std::slice::from_raw_parts(data.byte_ptr(), data.length() as usize) };
```

Use `CGImageDestination::with_url` to write straight to `~/Desktop/Captures/…png`.

**Clipboard:**
- Call `NSPasteboard.generalPasteboard.clearContents()`, then `setData:forType:` with PNG bytes for `NSPasteboardTypePNG` (`public.png`).
- Some older apps only read TIFF. Supply TIFF **lazily** via an `NSPasteboardItem` with an `NSPasteboardItemDataProvider`, so the large TIFF is produced only on demand.
- Avoid `writeObjects:[NSImage]`. It eagerly writes TIFF, which is uncompressed (about 22 MB for a full display).
- Also write `public.file-url` when the image was saved, so Finder and Slack pastes behave.

**Alternatives:**
- `image` 0.25.10 (2026-03-10) / `png` 0.18.1 (2026-02-14): the png-only feature cost **+49 KB** binary in isolation [M]. Marginal cost is about 0 because GPUI already links `image` with png and jpeg.
- Rejected as the primary path anyway: no HEIC, no colour-profile handling, and an RGBA conversion copy.
- Fine for Linux and Windows encoding later.

---

## 6. Annotator in GPUI

GPUI capabilities verified in source (`gpui-pre-0.3.14`, a snapshot of zed; `gpui` 0.3.0 on crates.io has the same API family) [M]:
- **Image display:**
  - `img(ImageSource::Render(Arc<RenderImage>))` or `window.paint_image(bounds, corner_radii, Arc<RenderImage>, frame_idx, grayscale)` (`window.rs:5547`).
  - `RenderImage::new(SmallVec<[image::Frame;1]>)` expects **BGRA** bytes (`assets.rs:42`), which matches SCK output, so it is a direct copy.
  - `window.drop_image(Arc<RenderImage>)` (`window.rs:5669`) frees the atlas texture. Call it when the annotator or pin closes, otherwise the memory stays.
- **Vector shapes:**
  - `canvas(prepaint, paint)` element (`elements/canvas.rs`).
  - `PathBuilder::stroke(width)` / `PathBuilder::fill()` with `move_to`, `line_to`, `arc_to`, `curve_to` and `build()`, then `window.paint_path(path, color)` (`path_builder.rs:63-284`, `window.rs:5224`). It is backed by `lyon_path` (already a GPUI dependency).
  - Arrows are one stroked shaft plus one filled triangle head. Boxes use `paint_quad` with a border, or a stroked path.
- **Text annotations:** normal GPUI text elements absolutely positioned over the canvas while editing. At export, draw the text with CoreText into the CG context (`objc2-core-text` is in the tree via GPUI) [J].
- **Pixel measure:** compute in image-pixel space (mouse position ÷ zoom × image scale) and render with a canvas plus a label.

Redaction (pixelate/blur):
- **CPU pixelate** for the selected rect: average each N×N block over the BGRA buffer, about 40 LOC. It is O(pixels) and takes under ~5 ms for 800×400 [J, not measured].
  - Apply it to a **copy of the region only**, store the result in the op, and re-upload only a small `RenderImage` patch drawn over the base image.
  - Pixelate is the safe redaction choice: block averages with N ≥ 12 are not reversible in practice. A low-radius Gaussian blur on text can be partially reversed.
- **CoreImage** (`objc2-core-image` 0.3.2): CIPixellate 800×400 took 139 ms cold / 29 ms warm, and CIGaussianBlur took 1.06 s cold / 35 ms warm [M]. A CIContext spins up Metal and caches. Use it only at export, if a "smooth blur" style is added. Not needed for MVP.
- For **solid-box redaction**, the safest option, just fill a rect.

Undo stack [J]:
- `Vec<Op>` plus a `cursor: usize`. `Op` is an enum: `Arrow{from,to,color,width}`, `Rect{…}`, `Text{pos,string,size,color}`, `Redact{rect, style, patch: Arc<RenderImage>}`, `Crop{rect}`, `Measure{…}`.
- Undo moves the cursor back. Redo moves it forward. A new op truncates everything after the cursor.
- Crop is an op too: render applies the latest crop as a viewport. The base bitmap is never mutated, so every step stays undoable and memory equals base + redaction patches.

Export [J]:
- Allocate a `CGBitmapContext` the size of the (cropped) base.
- `CGContextDrawImage(base)`, then replay the ops: CG paths for arrows and boxes, `CGContextDrawImage(patch)` for redactions, CoreText for text.
- `CGBitmapContextCreateImage`, then the ImageIO/pasteboard path from §5.
- About 200 LOC. This is deterministic and resolution-exact, so no GPU readback is needed.
- Re-rendering through GPUI offscreen is not available as a public API in GPUI, so CG replay is the path.

Phase: MVP gets arrow, box, solid/pixelate redact, crop, copy/save. Text, measure and blur come next.

---

## 7. PII auto-blur

Inputs: OCR lines with per-range boxes (`boundingBoxForRange`).

Recommendation:
- Use the **`regex` crate**. It is 1.13.2 (2026-11-18) and already a **non-optional** GPUI dependency (`regex@^1.5` in the gpui 0.3.0 dependency list), so the marginal binary and dep cost is about 0 [R/M].
- The OCR runs in the helper process anyway, so do detection in the worker too and return `{redact: [rect]}`. The UI process then applies pixelate ops; they are pre-inserted in the undo stack so the user can undo an auto-redaction. That matches the "Auto-Redacted" badge in the render.
- `regex-lite` 0.1.9 would be smaller, but it is pointless since `regex` is already linked.
- Hand-rolled prefix matchers (~80 LOC) are viable if GPUI ever drops `regex`.

Starter patterns [J]:

| Kind | Pattern |
|---|---|
| Stripe | `\b[sr]k_(live\|test)_[A-Za-z0-9]{16,}` |
| GitHub | `\bgh[pousr]_[A-Za-z0-9]{36,}`, `github_pat_[A-Za-z0-9_]{50,}` |
| AWS | `\b(AKIA\|ASIA)[A-Z0-9]{16}\b` |
| Slack | `xox[baprs]-[A-Za-z0-9-]{10,}` |
| OpenAI / Anthropic-style | `\bsk-[A-Za-z0-9_-]{20,}` |
| Google | `AIza[0-9A-Za-z_-]{35}` |
| JWT | `eyJ[\w-]+\.[\w-]+\.[\w-]+` |
| Email | `[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}` |
| Generic `KEY=value` | lines matching `(?i)(secret\|token\|password\|api_?key)\s*[:=]\s*\S{8,}`, redact the value span |

OCR noise handling: OCR confuses `0/O` and `l/1`, so match case-sensitively on prefixes but be tolerant in bodies. Also redact high-entropy tokens (Shannon entropy > 3.5 bits/char and length ≥ 24) [J].

Mapping:
- Character range of the match → `VNRecognizedText.boundingBoxForRange` → normalized rect → pixel rect (formula in §4).
- Inflate by 2–4 px.
- The design shows the `sk_live_` prefix left visible. To keep a prefix, compute the box for the suffix range only.

---

## 8. Pin floating

GPUI capability check (source) [M]:
- `WindowOptions { kind: WindowKind::Floating (NSFloatingWindowLevel, above normal windows) or PopUp (level 101, all Spaces), titlebar: None, is_resizable, window_background: Transparent, focus, … }`.
- Drag: call `window.start_window_move()` (`window.rs:3398`) from `on_mouse_down`.
- Close: an Esc key binding calls `window.remove_window()`.
- Image: `img(Render(Arc<RenderImage>))`. Call `drop_image` on close.
- Zoom and opacity via scroll or modifiers are app-level code.

Caveat:
- `titlebar: None` still produces a `Titled` style mask (§2), so there are no traffic lights, but the window keeps a titled-window shadow and constraints.
- For a true borderless card, set `setStyleMask:` via objc2 through `HasWindowHandle` after open, or accept it as is.
- Exclude pins from later captures with `SCContentFilter(... excludingApplications:[self])`, or optionally include them.

Memory: one CPU copy plus one GPU texture per pin. A 1280×720@2x pin is about 15 MB (7.4 MB CPU + 7.4 MB GPU) [J]. Pins are user-initiated, so they are acceptable above the idle budget. Show the RAM cost in the pin's context menu.

---

## 9. Windows / Linux (later, behind `trait Capture`, `trait Ocr`, `trait Clipboard`)

- **Windows:**
  - Capture: `Windows.Graphics.Capture` via `windows-capture` 2.0.1 (2026-08-08, 2.6 M recent downloads) or directly via the `windows` crate (GPUI already uses `windows` ^0.62).
  - Windows 11 can drop the yellow capture border (`IsBorderRequired = false`, which needs capability consent).
  - OCR: `Windows.Media.Ocr.OcrEngine`, a built-in WinRT API using installed language packs, with no deps beyond `windows`.
  - Clipboard: `CF_DIBV5` plus the registered "PNG" format.
  - [R: crates.io; Microsoft Learn docs for `Windows.Graphics.Capture` / `Windows.Media.Ocr`. Not fetched today.]
- **Linux:**
  - Capture: `org.freedesktop.portal.Screenshot` via `ashpd` 0.14.3 (2026-11-21). On Wayland it is interactive and compositor-driven, and returns a file URI. Overlay and freeze are not possible on Wayland, so use the portal's own UI. X11 can use `xcap`.
  - OCR: optional `ocrs` 0.14.0 (pure Rust, Latin only, downloads models) or system tesseract (`tesseract` crate 0.15.2, 2025-04-19; `leptess` last release 2023-02-21, stale). Make it a runtime-optional feature.

---

## Phase suggestion

| Phase | Scope |
|---|---|
| **MVP** | SCK full and area capture with freeze overlay (raw NSPanel); copy to clipboard (PNG); save via ImageIO (PNG/JPEG); annotator (arrow, box, pixelate/solid redact, crop, undo); pin; OCR + QR via the `--ocr-worker` helper (fast plus accurate with fallback chain); PII auto-redact (regex). |
| **Phase 2** | Manual scrolling capture (row-hash stitcher); HEIC; text and measure tools; window-capture mode (`SCContentFilter(desktopIndependentWindow:)`, with shadow handling); 1x export scale. |
| **Phase 3** | Auto-scroll (Accessibility permission); CoreImage blur style; optional macOS 26 `captureScreenshot` HDR path; Windows/Linux backends. |

## Risks

1. **Vision memory residency:** about 27–30 MB is retained after OCR [M]. Mitigated by the helper process. Without it, the 25 MB idle goal fails.
2. **Accurate-OCR e5rt failure and 25–57 s cold stall** in unsigned CLI builds on macOS 27.0.1 [M]. Verify in the signed `.app`; ship the fallback chain and timeout.
3. **Monthly TCC re-consent and privacy indicator** cannot be avoided for SCK screenshots [R]. A stuck indicator if a capture never completes [R: Cap #2339]. Always resolve completions and avoid capture loops.
4. **First-capture latency** of 0.3–0.6 s [M] makes the hotkey feel slow. Give visual feedback (cursor change) immediately.
5. **GPUI window style** (`titlebar: None` means Titled) blocks menu-bar coverage. Use a raw NSPanel or objc2 post-hoc fixes.
6. **Transient RAM:** each display costs about 22 MB of BGRA, plus about 22 MB when uploaded to GPUI, plus encoder spikes (HEIC reached 78 MB RSS) [M]. Release everything on close and verify with `footprint`/`vmmap` in CI-like manual checks.
7. **objc2 framework crates** were last released 2025-10-04, although the repo is active (2026-12-10 commit for Xcode 27.2). macOS 27-only APIs need a git dependency until a release ships. Nothing in this plan needs macOS 27 APIs.
8. GPUI on crates.io is young: `gpui` 0.3.0 (2026-12-09) and the `gpui-pre` snapshots. APIs such as `paint_path` and `drop_image` may shift. Pin exact versions.

## Revisit when

- The objc2 framework crates publish a 0.4/0.3.3 release: bump, and check for macOS 27 SCK/Vision additions.
- Apple ships an ObjC-callable successor to VNRecognizeTextRequest, or deprecates VN* requests in favour of the Swift-only `RecognizeTextRequest`. Then consider a tiny Swift shim inside the helper.
- Apple documents or changes the screen-capture re-consent cadence, or offers an entitlement for screenshot utilities.
- The minimum macOS is raised to ≥ 15.2 (use `captureImageInRect` everywhere) or ≥ 26 (use `captureScreenshotWithRect` with `fileURL` direct output and HDR).
- GPUI exposes window level or style-mask control, or an offscreen render-to-image API. Then reconsider the GPUI overlay and GPU-based export.
- Measured idle RSS with the helper design is over 25 MB. Then profile GPUI's baseline first (out of scope here).
- Users report scrolling-capture demand: start phase 2 earlier.

## Sources

- crates.io API (fetched 2026-12-19): `objc2` 0.6.5 (2026-10-05); `objc2-screen-capture-kit`, `objc2-vision`, `objc2-image-io`, `objc2-core-image`, `objc2-core-graphics`, `objc2-app-kit` all 0.3.2 (2025-10-04); `xcap` 0.10.2 (2026-12-19); `screenshots` 0.8.10 (2024-03-01); `screencapturekit` 12.0.2 (2026-12-10); `image` 0.25.10 (2026-03-10); `png` 0.18.1 (2026-02-14); `regex` 1.13.2 (2026-11-18); `regex-lite` 0.1.9; `gpui` 0.3.0 (2026-12-09); `gpui-pre` 0.3.16 (2026-12-07); `windows-capture` 2.0.1 (2026-08-08); `ashpd` 0.14.3 (2026-11-21); `ocrs` 0.14.0 (2026-11-08); `tesseract` 0.15.2 (2025-04-19); `leptess` 0.14.0 (2023-02-21).
- GitHub last commits: madsmtm/objc2 2026-12-10; nashaofu/xcap 2026-12-19; zed-industries/gpui 2026-12-19; robertknight/ocrs 2026-12-13.
- Apple SDK headers: `MacOSX27.0.sdk` `CGWindow.h`, `CGDirectDisplay.h`, `SCScreenshotManager.h`.
- Apple docs JSON: [SCScreenshotManager](https://developer.apple.com/documentation/screencapturekit/scscreenshotmanager), [VNRecognizeTextRequest](https://developer.apple.com/documentation/vision/vnrecognizetextrequest), [RecognizeDocumentsRequest](https://developer.apple.com/documentation/vision/recognizedocumentsrequest) (Swift-only, 26.0), [ImageAnalyzer](https://developer.apple.com/documentation/visionkit/imageanalyzer) (Swift-only), [RecognizeTextRequest](https://developer.apple.com/documentation/vision/recognizetextrequest) (Swift-only, 15.0), [persistent-content-capture](https://developer.apple.com/documentation/bundleresources/entitlements/com.apple.developer.persistent-content-capture).
- Permission and indicator reports: [9to5Mac](https://9to5mac.com/2024/08/14/macos-sequoia-screen-recording-prompt-monthly/), [iDownloadBlog](https://www.idownloadblog.com/2024/10/09/macos-sequoia-15-1-macos-screen-recording-prompts-frequency-reduced/), [tinyapps](https://tinyapps.org/blog/202409180700_disable_sequoia_nag.html), [hop.tools](https://hop.tools/blog/the-screen-recording-permission-that-keeps-coming-back/), [lazur.app](https://www.lazur.app/blog/screen-recording-keeps-resetting-mac), [Cap #2339](https://github.com/CapSoftware/Cap/issues/2339), [Apple forum 732962](https://developer.apple.com/forums/thread/732962), [Crabfleet indicator notes](https://docs.crabfleet.ai/screen-recording-indicator.html).
- Scrolling capture: [machow2](https://machow2.com/easy-ways-take-rolling-screenshot-mac-free/), [bitdoze](https://www.bitdoze.com/shottr-mac-screenshot-tool/), [screensnap](https://www.screensnap.pro/blog/shottr-mac-review), [ctorx/Shottr](https://github.com/ctorx/Shottr).
- Local source inspected: `~/.cargo/registry/src/*/gpui-pre-0.3.14`, `gpui-pre-macos-0.3.14`; downloaded `xcap-0.10.2`, `screencapturekit-12.0.2`, `objc2-*-0.3.2` (in `/tmp/kres/dl`).
