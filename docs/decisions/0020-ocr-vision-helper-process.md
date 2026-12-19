# 0020. OCR and QR via Apple Vision in a short-lived helper process; PII blur with `regex`

- **Status:** Accepted
- **Date:** 2026-12-19

## Context
The capture module needs "Recognize Text / QR" (⌃⌥⌘O) and the annotator's "Auto-Redacted" behaviour (e.g. masking an `sk_live_…` key). Vision's `VNRecognizeTextRequest` (10.15) and `VNDetectBarcodesRequest` (10.13) are ObjC-callable via `objc2-vision` 0.3.2; the newer `RecognizeTextRequest` (15.0), `RecognizeDocumentsRequest` (26.0) and VisionKit `ImageAnalyzer` (13.0) are Swift-only. The design says "VisionKit OCR"; the recommended path is Vision.

Measured (report 04, full display 2940×1912): fast OCR 0.2–1.6 s cold, 103–147 ms warm; accurate rev 3 25–57 s cold or failing with `CRImageReaderError.e5rtError(... 13)` in unsigned CLI builds, 106–232 ms once loaded; accurate rev 2 2.0 s cold, 115–134 ms warm; QR on a 248×248 code 981 ms cold, 7–8 ms warm. 33 accurate-mode languages. **Memory:** footprint rose from 1.8 MB to 60–65 MB during OCR and stayed at 29.3 MB after the autorelease pool drained and 3 s passed (Vision keeps model caches resident; report summary: ~27–30 MB); RSS peaked at 110–137 MB. In-process OCR therefore permanently breaks the < 25 MB idle budget (ADR-0014). `regex` 1.13.2 is already a non-optional GPUI dependency.

## Decision
Run Vision text recognition and barcode detection in a helper subprocess — the same binary launched as `kestrel --ocr-worker` — fed PNG bytes over stdin (or a temp path) and returning JSON lines (`{text, conf, bbox}`, `{qr, bbox}`, `{redact: [rect]}`); keep it alive ~30–60 s after the last request, then let it exit, with a fallback chain accurate (latest) → accurate rev 2 → fast and a 5 s timeout. Detect PII in the worker with the `regex` crate already in GPUI's tree over OCR lines, mapping matches through `boundingBoxForRange` to pixel rects that the UI inserts as undoable pixelate ops.

## Alternatives considered

### Option A — Vision in the menu-bar process
- **What:** Call Vision directly from the main app.
- **Pros:** No IPC; warm model always.
- **Cons:** ~27–30 MB retained after OCR; 60–137 MB peaks.
- **Why not:** Breaks the < 25 MB idle goal permanently.

### Option B — VisionKit `ImageAnalyzer` / `RecognizeDocumentsRequest` via a Swift shim
- **What:** Live Text overlay or document structure.
- **Pros:** Newer Apple APIs.
- **Cons:** Swift-only; adds swiftc and `swift-bridge`/`swift-rs` plumbing; ImageAnalyzer needs an NSView host.
- **Why not:** Not worth it for MVP; document structure not needed.

### Option C — `ocrs` or Tesseract
- **What:** Cross-platform OCR.
- **Cons:** ocrs is Latin-only, downloads models of a few MB, heavier CPU model; Tesseract is poor on UI text.
- **Why not:** Linux-only options later.

### Option D — `regex-lite` 0.1.9 or hand-rolled matchers for PII
- **Pros:** Smaller in isolation / no dependency.
- **Cons:** `regex` is already linked by GPUI, so `regex-lite` saves nothing.
- **Why not:** Hand-rolled prefix matchers (~80 LOC) only if GPUI drops `regex`.

## Consequences
- Good: idle footprint unaffected; the OS reclaims Vision memory when the worker exits; kill-and-respawn makes the timeout safe; ~0 marginal binary for PII detection.
- Bad / tradeoffs: a cold model load (0.2–2 s) on the first OCR after idle — show a spinner; IPC code in both directions.
- Risks: the accurate rev 3 e5rt failure and 25–57 s stall must be re-validated inside the signed `.app` early in phase 1 (likely cause is the unsigned environment — unverified). OCR confuses `0/O` and `l/1`, so PII patterns are tolerant in bodies; auto-redactions must be undoable. Whether the PII patterns' false-positive rate is acceptable is `Not recorded`.

## Revisit when
- Apple ships an ObjC-callable successor to `VNRecognizeTextRequest` or deprecates VN* requests (then a small Swift shim inside the helper).
- Measured idle footprint with the helper design exceeds 25 MB.
- GPUI drops `regex`.

## Sources
- `docs/research/04-screenshot-ocr.md` §4, §7, Risks, Phase suggestion.
- https://developer.apple.com/documentation/vision/vnrecognizetextrequest ; https://developer.apple.com/documentation/vision/recognizetextrequest ; https://developer.apple.com/documentation/vision/recognizedocumentsrequest ; https://developer.apple.com/documentation/visionkit/imageanalyzer
- https://crates.io/api/v1/crates/gpui/0.3.0/dependencies
